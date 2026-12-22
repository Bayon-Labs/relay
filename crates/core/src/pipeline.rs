use crate::facebook::{Facebook, publishable_page};
use crate::fetch::{FetchErrorKind, FetchReport, FetchRequest, FetchStep, FetchedVideo};
use crate::library::{Library, LibraryFiles, LibraryModel};
use crate::link::{FoundLink, find_links};
use crate::schedule::{Clock, ScheduleWindow, SystemClock};
use crate::tools::{ToolsReport, ToolsRun, ToolsStatus};
use crate::transform::{TransformInput, TransformReport, TransformRequest, TransformStep};
use crate::{
    BannerAction, FacebookModel, Failure, FailureKind, HistoryEntry, Job, JobId, JobStatus,
    Language, Notice, Page, PageId, PostType, PublishErrorKind, PublishPhase, PublishReport,
    PublishRequest, PublishStep, Publisher, PublisherErrorKind, Secrets, Stage, Store, Uploaded,
    VideoInfo, VideoRef,
};
use crate::{FailureCategory, StatsEvent, StatsEventKind};
use crate::{NoNotifier, Notification, NotificationKind, Notifier, Settings};

/// How long a rate-limited publish waits before it retries.
pub const PUBLISH_RETRY_DELAY: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// How long a Page that reached its daily Reel limit is treated as still at it.
pub const REEL_LIMIT_WINDOW: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// What the app asks the core to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// The Owner pasted text; every TikTok link in it becomes a waiting Job.
    AddLinks { text: String },
    /// On launch: install any missing tools and check for updates.
    CheckTools,
    /// The Owner pressed Update tools.
    UpdateTools,
    /// The Owner pressed Retry on a tools failure.
    RetryTools,
    /// Progress from the tools run the app is doing on a background task.
    RecordTools(ToolsReport),
    /// The Owner saved their Facebook developer app's App ID and App Secret.
    SaveFacebookApp { app_id: String, app_secret: String },
    /// Start the Facebook login. The app is listening on `redirect_uri`, a
    /// loopback address, for the browser to come back.
    ConnectFacebook { redirect_uri: String },
    /// The browser came back to the loopback redirect at `redirect_url`.
    FinishFacebookLogin { redirect_url: String },
    /// The app stopped waiting for the browser.
    CancelFacebookLogin,
    /// List the connected account's Pages again.
    RefreshPages,
    /// Make `page` the Default Page.
    SetDefaultPage { page: PageId },
    /// Forget the Facebook account, its Pages and their tokens.
    DisconnectFacebook,
    /// Progress from the fetch the app is doing on a background task.
    RecordFetch(FetchReport),
    /// Progress from the Transform the app is running on a background task.
    RecordTransform(TransformReport),
    /// The Owner pressed Retry on a failed Job: run its failed Stage again.
    RetryJob(JobId),
    /// The Owner pressed Continue without on a Job whose Transform failed:
    /// skip that Transform and carry on with the video and Description as
    /// they are.
    SkipTransform(JobId),
    /// The Owner pressed Update tools & retry: update the tools, then fetch
    /// every Job whose download tool broke again.
    UpdateToolsAndRetry,
    /// The connection is back after [`Event::ConnectionLost`]: Jobs waiting
    /// for it carry on.
    ConnectionRestored,
    /// The Owner edited a Job's Description at Review.
    EditDescription { job: JobId, description: String },
    /// The Owner chose the Page a Job publishes to, at Review.
    ChoosePage { job: JobId, page: PageId },
    /// The Owner chose when a Job publishes, at Review: `None` is Publish
    /// now, otherwise a time inside [`Pipeline::schedule_window`].
    SetPublishTime {
        job: JobId,
        at: Option<std::time::SystemTime>,
    },
    /// The Owner pressed Publish at Review. Nothing is published without it.
    Publish(JobId),
    /// The Owner pressed Post anyway at Review: publish even though History
    /// already has this video on this Page.
    PublishAnyway(JobId),
    /// Progress from the publish the app is doing on a background task.
    RecordPublish(PublishReport),
    /// The Owner clicked a published Job's post link.
    OpenPost(JobId),
    /// Measure the Library against its cap: on launch. (The core also checks
    /// after each Fetch.)
    CheckLibrary,
    /// The Owner chose a new Library folder. New videos are fetched there;
    /// files already fetched stay where they are.
    SetLibraryFolder { folder: std::path::PathBuf },
    /// The Owner chose the Library's size cap, in bytes.
    SetLibraryCap { bytes: u64 },
    /// The Owner pressed Clean up: work out what to delete, for them to confirm.
    CleanUpLibrary,
    /// The Owner confirmed the cleanup in the read model.
    ConfirmCleanup,
    /// The Owner cancelled the cleanup.
    CancelCleanup,
    /// The time an [`Event::RetryLater`] named has come: Jobs waiting for
    /// it carry on.
    RetryDue,
    /// The Owner dragged a waiting Job to `to`, its new index in the Queue.
    MoveJob { job: JobId, to: usize },
    /// The Owner moved a waiting Job one place up with the keyboard: it
    /// swaps with the waiting Job just before it.
    MoveJobEarlier(JobId),
    /// The Owner moved a waiting Job one place down with the keyboard: it
    /// swaps with the waiting Job just after it.
    MoveJobLater(JobId),
    /// The Owner cancelled a waiting or running Job. A Job publishing can't
    /// be cancelled; one waiting to publish goes back to Review.
    CancelJob(JobId),
    /// The Owner removed a Job from the Queue, cancelling it first if it's
    /// running. History keeps what it published.
    RemoveJob(JobId),
    /// The Owner set their Channel's TikTok handle; empty clears it.
    SetChannel { handle: String },
    /// The Owner turned notifications on or off.
    SetNotifications { enabled: bool },
    /// The Owner turned the Transform named `name` on or off.
    SetTransformEnabled { name: String, enabled: bool },
    /// The Owner saved Instructions for the Transform named `name`; blank
    /// clears them.
    SetTransformInstructions { name: String, instructions: String },
    /// Whether the Transform named `name` can run, such as once its Local
    /// Models are installed. Jobs that reach one that isn't ready wait there.
    /// Every Transform is ready until told otherwise; not saved.
    SetTransformReady { name: String, ready: bool },
}

/// What changed after a [`Command`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    JobAdded(JobId),
    /// The app should open `url` in the system browser.
    OpenBrowser {
        url: String,
    },
    /// Facebook is connected and its Pages are listed.
    FacebookConnected,
    PagesRefreshed,
    DefaultPageSet(PageId),
    FacebookDisconnected,
    Notice(Notice),
    Failed(Failure),
    /// The app should do this tools run with [`crate::run_tools`] on a
    /// background task, feeding its reports back with [`Command::RecordTools`].
    ToolsRunRequested(ToolsRun),
    /// The tools status in the read model changed.
    ToolsChanged,
    /// The app should do this fetch with [`crate::run_fetch`] on a background
    /// task, feeding its reports back with [`Command::RecordFetch`].
    FetchRequested(FetchRequest),
    /// The app should run this Transform with [`crate::run_transform`] on a
    /// background task, feeding its reports back with [`Command::RecordTransform`].
    TransformRequested(TransformRequest),
    /// A Job's Stage, status, info or progress changed.
    JobChanged(JobId),
    /// A removed Job's video is gone for good, its Library files deleted.
    /// The app should have each Transform [`crate::Transform::forget`] it.
    VideoRemoved(String),
    /// A Job reached Review and waits for the Owner.
    ReadyForReview(JobId),
    /// A fetch found the connection down, so fetching waits. The app should
    /// watch for the connection to return, then send
    /// [`Command::ConnectionRestored`].
    ConnectionLost,
    /// The app should do this publish with [`crate::run_publish`] on a
    /// background task, feeding its reports back with [`Command::RecordPublish`].
    PublishRequested(PublishRequest),
    /// A Job is published and written to History.
    Published(JobId),
    /// The Library's usage, cap or cleanup changed.
    LibraryChanged,
    /// The Owner chose a new Library folder: the app should fetch into it.
    LibraryFolderChanged(std::path::PathBuf),
    /// The Library has just gone over its size cap; an alert says so.
    LibraryOverCap,
    /// A publish waits to retry: the app should send [`Command::RetryDue`]
    /// at `at`.
    RetryLater {
        at: std::time::SystemTime,
    },
    /// Waiting Jobs changed places in the Queue.
    QueueReordered,
    /// A running or waiting Job was cancelled: the app should stop any work
    /// it's doing for it. Its reports are ignored from now on.
    JobCancelled(JobId),
    /// A Job left the Queue.
    JobRemoved(JobId),
    /// The Owner's settings changed.
    SettingsChanged,
}

/// A snapshot of everything the app renders.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReadModel {
    /// The Queue, in Queue order.
    pub queue: Vec<Job>,
    /// Notices for the Owner, oldest first.
    pub notices: Vec<Notice>,
    /// Failures for the Owner to act on, oldest first.
    pub alerts: Vec<Failure>,
    /// The managed download tools (yt-dlp and ffmpeg).
    pub tools: ToolsStatus,
    /// The Facebook connection and its Pages.
    pub facebook: FacebookModel,
    /// A fetch found the connection down; fetching waits until it's back.
    pub offline: bool,
    /// Every finished Job, oldest first.
    pub history: Vec<HistoryEntry>,
    /// The Library folder, its size cap and usage, and any pending cleanup.
    pub library: LibraryModel,
    /// What happened in the pipeline, oldest first: Stats are computed from
    /// these with [`ReadModel::stats`].
    pub stats_events: Vec<StatsEvent>,
    /// The Owner's Channel and notification settings.
    pub settings: Settings,
    /// When each Page last reached its daily Reel limit, within the last
    /// [`REEL_LIMIT_WINDOW`]: Jobs to it post as Page Videos until then.
    pub reel_limits: std::collections::HashMap<PageId, std::time::SystemTime>,
}

impl ReadModel {
    /// The Page `job` publishes to: the one chosen at Review, else the
    /// Default Page.
    pub fn target_page(&self, job: &Job) -> Option<&Page> {
        let id = job.page.as_ref().or(self.facebook.default_page.as_ref())?;
        self.facebook.pages.iter().find(|p| p.id == *id)
    }

    /// The author of `job`'s video, if a Channel is set and it isn't the
    /// Owner's: shown as a warning at Review.
    pub fn other_author<'a>(&self, job: &'a Job) -> Option<&'a str> {
        // The Channel is a TikTok handle; YouTube videos aren't checked.
        if job.source_url.starts_with("https://www.youtube.com/") {
            return None;
        }
        self.settings.other_author(&job.info.as_ref()?.author)
    }

    /// The Job ready for Review after `current`, wrapping round to the
    /// first; from none or a Job not ready, the first one ready.
    pub fn next_for_review(&self, current: Option<JobId>) -> Option<JobId> {
        step_through(self.ready_for_review(), current)
    }

    /// The Job ready for Review before `current`, wrapping round to the
    /// last; from none or a Job not ready, the last one ready.
    pub fn previous_for_review(&self, current: Option<JobId>) -> Option<JobId> {
        let mut ready = self.ready_for_review();
        ready.reverse();
        step_through(ready, current)
    }

    fn ready_for_review(&self) -> Vec<JobId> {
        self.queue
            .iter()
            .filter(|j| j.status == JobStatus::ReadyForReview)
            .map(|j| j.id)
            .collect()
    }

    /// One banner per way Jobs have failed, in Queue order: Jobs that failed
    /// the same way share a banner instead of repeating the error.
    pub fn banners(&self) -> Vec<Banner> {
        let mut banners: Vec<Banner> = Vec::new();
        for job in &self.queue {
            let Some(failure) = &job.failure else {
                continue;
            };
            // A category is one banner whatever the Page; other failures
            // share one only when they read the same.
            let same = |b: &&mut Banner| match failure.kind {
                FailureKind::Other => {
                    b.failure.kind == FailureKind::Other
                        && b.failure.title == failure.title
                        && b.failure.cause == failure.cause
                        && b.failure.action == failure.action
                }
                kind => b.failure.kind == kind,
            };
            match banners.iter_mut().find(same) {
                Some(banner) => banner.jobs.push(job.id),
                None => banners.push(Banner {
                    kind: failure.fetch_kind(),
                    publish_kind: failure.publish_kind(),
                    action: failure.kind.banner_action(),
                    failure: failure.clone(),
                    jobs: vec![job.id],
                }),
            }
        }
        banners
    }
}

fn step_through(ids: Vec<JobId>, current: Option<JobId>) -> Option<JobId> {
    let at = current.and_then(|c| ids.iter().position(|&id| id == c));
    match at {
        Some(i) => ids.get(i + 1).or(ids.first()).copied(),
        None => ids.first().copied(),
    }
}

/// A banner across the top for every Job that failed the same way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Banner {
    /// The Fetch failure category, when it's a Fetch failure.
    pub kind: Option<FetchErrorKind>,
    /// The publish failure category, when it's a publish failure.
    pub publish_kind: Option<PublishErrorKind>,
    /// The button the banner offers.
    pub action: BannerAction,
    /// The first Job's failure; the others differ only in their details.
    pub failure: Failure,
    /// The Jobs that failed this way, in Queue order.
    pub jobs: Vec<JobId>,
}

impl Banner {
    /// The failure's title, with the number of Jobs when there are several.
    pub fn title(&self) -> String {
        match self.jobs.len() {
            1 => self.failure.title.clone(),
            n => format!("{} ({n} Jobs)", self.failure.title),
        }
    }
}

/// The pipeline core. Send it [`Command`]s with [`Pipeline::execute`], which
/// returns the [`Event`]s they caused, and render [`Pipeline::read_model`].
pub struct Pipeline<S: Store> {
    store: S,
    model: ReadModel,
    next_id: u64,
    facebook: Option<Facebook>,
    /// The names of the Transforms each Job runs between Fetch and Review,
    /// in order. Empty in v1.
    transforms: Vec<String>,
    /// The Transforms that can't run yet: see [`Command::SetTransformReady`].
    transforms_not_ready: Vec<String>,
    library: Option<Library>,
    /// What scheduled times are checked against, and Stats events stamped by.
    clock: Box<dyn Clock>,
    /// When each running Job's Fetch or publish started, for Stats.
    started: std::collections::HashMap<JobId, std::time::SystemTime>,
    /// The Job whose publish is checking whether its Reel was already
    /// posted ([`PublishPhase::Recover`]).
    recovering: Option<JobId>,
    /// Shows macOS notifications when the Owner has them on.
    notifier: Box<dyn Notifier>,
}

impl<S: Store> Pipeline<S> {
    /// Opens the pipeline, restoring the saved Queue from `store`.
    ///
    /// A Job that was running when vidpipe quit waits to run its Stage
    /// again: the last finished Stage is what was saved.
    pub fn open(mut store: S) -> Result<Self, Failure> {
        let mut queue = store.load_queue().map_err(Failure::queue_not_loaded)?;
        let history = store.load_history().map_err(Failure::history_not_loaded)?;
        for job in &mut queue {
            if job.status != JobStatus::Running {
                continue;
            }
            if job.stage == Stage::Publish
                && matches!(job.uploaded, Some(Uploaded::PageVideo { .. }))
            {
                // The post may or may not have been made, and Facebook can't
                // tell: the Owner decides.
                job.status = JobStatus::Failed;
                job.failure = Some(Failure::publish_interrupted());
                job.uploaded = None;
            } else {
                // Nothing posted yet starts over, and a Reel resumes from its
                // upload: neither can post twice.
                job.status = JobStatus::Waiting;
            }
        }
        let next_id = queue.iter().map(|j| j.id.0).max().unwrap_or(0) + 1;
        let mut alerts = Vec::new();
        let stats_events = store.load_stats_events().unwrap_or_else(|error| {
            alerts.push(Failure::stats_not_loaded(error));
            Vec::new()
        });
        let settings = match store.load_settings() {
            Ok(settings) => settings.unwrap_or_default(),
            Err(error) => {
                alerts.push(Failure::settings_not_loaded(error));
                Settings::default()
            }
        };
        Ok(Self {
            store,
            model: ReadModel {
                queue,
                notices: Vec::new(),
                alerts,
                tools: ToolsStatus::default(),
                facebook: FacebookModel::default(),
                offline: false,
                history,
                library: LibraryModel::default(),
                stats_events,
                settings,
                reel_limits: std::collections::HashMap::new(),
            },
            next_id,
            facebook: None,
            transforms: Vec::new(),
            transforms_not_ready: Vec::new(),
            library: None,
            clock: Box::new(SystemClock),
            started: std::collections::HashMap::new(),
            recovering: None,
            notifier: Box::new(NoNotifier),
        })
    }

    /// Records a Stats event; a failure to save it becomes an alert.
    fn record(&mut self, kind: StatsEventKind) -> Option<Event> {
        let event = StatsEvent {
            at: self.clock.now(),
            kind,
        };
        match self.store.append_stats_event(&event) {
            Ok(()) => {
                self.model.stats_events.push(event);
                None
            }
            Err(error) => Some(self.alert(Failure::stats_not_saved(error))),
        }
    }

    /// How long the Job's Fetch or publish has taken so far.
    fn elapsed(&mut self, id: JobId) -> std::time::Duration {
        let now = self.clock.now();
        self.started
            .remove(&id)
            .and_then(|start| now.duration_since(start).ok())
            .unwrap_or_default()
    }

    /// The Job at `index` failed its Stage this way: record it for Stats.
    fn record_failure(&mut self, index: usize, category: FailureCategory) -> Option<Event> {
        let job = self.model.queue[index].id;
        self.started.remove(&job);
        self.record(StatsEventKind::Failed { job, category })
    }

    /// Gives the pipeline its Facebook ports, restoring the saved connection.
    pub fn with_facebook(
        mut self,
        publisher: impl Publisher + 'static,
        secrets: impl Secrets + 'static,
    ) -> Self {
        let facebook = Facebook::attach(
            Box::new(publisher),
            Box::new(secrets),
            &mut self.store,
            &mut self.model,
        );
        self.facebook = Some(facebook);
        self
    }

    /// Gives the pipeline its Library file store, restoring the saved folder
    /// and size cap, or `default_folder` and the default cap.
    pub fn with_library(
        mut self,
        files: impl LibraryFiles + 'static,
        default_folder: std::path::PathBuf,
    ) -> Self {
        let library = Library::attach(
            Box::new(files),
            default_folder,
            &mut self.store,
            &mut self.model,
        );
        self.library = Some(library);
        self
    }

    /// Sets the Transforms each Job runs between Fetch and Review, by name,
    /// in order. The app runs the matching [`crate::Transform`] for each
    /// [`Event::TransformRequested`] index.
    pub fn with_transforms(mut self, names: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.transforms = names.into_iter().map(Into::into).collect();
        self
    }

    /// Sets the clock scheduled times are checked against and Stats events
    /// are stamped by. The Mac's clock unless set.
    /// Attaches the notifier that shows the Owner's notifications.
    pub fn with_notifier(mut self, notifier: impl Notifier + 'static) -> Self {
        self.notifier = Box::new(notifier);
        self
    }

    pub fn with_clock(mut self, clock: impl Clock + 'static) -> Self {
        self.clock = Box::new(clock);
        self
    }

    /// The times the Job's post can be scheduled for right now, for the date
    /// and time picker at Review. Known once Fetch has finished.
    pub fn schedule_window(&self, job: JobId) -> Option<ScheduleWindow> {
        let job = &self.model.queue[self.job_index(job)?];
        let plan = job.post_plan()?;
        Some(ScheduleWindow::for_post(plan.post_type, self.clock.now()))
    }

    /// Checks the Job at `index`'s scheduled time, if any, against the
    /// window as of now.
    fn check_publish_time(&self, index: usize) -> Result<(), Failure> {
        let job = &self.model.queue[index];
        let Some(at) = job.publish_at else {
            return Ok(());
        };
        let post_type = job
            .post_plan()
            .map_or(PostType::Reel, |plan| plan.post_type);
        let window = ScheduleWindow::for_post(post_type, self.clock.now());
        window
            .check(at)
            .map_err(|problem| Failure::schedule_outside_window(problem, post_type, at, &window))
    }

    fn set_publish_time(&mut self, id: JobId, at: Option<std::time::SystemTime>) -> Vec<Event> {
        let Some(index) = self.reviewable(id) else {
            return Vec::new();
        };
        let previous = self.model.queue[index].publish_at;
        self.model.queue[index].publish_at = at;
        if let Err(failure) = self.check_publish_time(index) {
            self.model.queue[index].publish_at = previous;
            return vec![self.alert(failure)];
        }
        let mut events = vec![Event::JobChanged(id)];
        events.extend(self.save(index));
        events
    }

    /// The Transforms' names, in order.
    pub fn transforms(&self) -> &[String] {
        &self.transforms
    }

    pub fn read_model(&self) -> &ReadModel {
        &self.model
    }

    /// The time now by the Pipeline's clock: render scheduled posts and
    /// History as of this.
    pub fn now(&self) -> std::time::SystemTime {
        self.clock.now()
    }

    pub fn execute(&mut self, command: Command) -> Vec<Event> {
        let mut events = self.handle(command);
        self.apply_reel_limits();
        events.extend(self.start_next());
        events
    }

    /// Jobs not yet on their way to Facebook post as Page Videos while their
    /// Page is at its daily Reel limit, and as planned once the window passed.
    fn apply_reel_limits(&mut self) {
        let now = self.clock.now();
        self.model
            .reel_limits
            .retain(|_, at| now.duration_since(*at).unwrap_or_default() < REEL_LIMIT_WINDOW);
        let default_page = self.model.facebook.default_page.clone();
        for job in &mut self.model.queue {
            let on_its_way = job.status == JobStatus::Published
                || job.uploaded.is_some()
                || (job.stage == Stage::Publish && job.status == JobStatus::Running);
            if on_its_way {
                continue;
            }
            let page = job.page.as_ref().or(default_page.as_ref());
            job.reel_limit_reached = page.is_some_and(|p| self.model.reel_limits.contains_key(p));
        }
    }

    fn handle(&mut self, command: Command) -> Vec<Event> {
        match command {
            Command::AddLinks { text } => self.add_links(&text),
            Command::CheckTools => self.start_tools(ToolsRun::Launch),
            Command::UpdateTools => self.start_tools(ToolsRun::Update),
            Command::RetryTools => match self.model.tools.retry_run() {
                Some(run) => self.start_tools(run),
                None => Vec::new(),
            },
            Command::RecordTools(report) => self.record_tools(report),
            Command::SaveFacebookApp { app_id, app_secret } => {
                self.on_facebook(|fb, _, model| fb.save_app(&app_id, &app_secret, model))
            }
            Command::ConnectFacebook { redirect_uri } => {
                self.on_facebook(|fb, _, model| fb.connect(&redirect_uri, model))
            }
            Command::FinishFacebookLogin { redirect_url } => {
                let mut events = self
                    .on_facebook(|fb, store, model| fb.finish_login(&redirect_url, store, model));
                if events.contains(&Event::FacebookConnected) {
                    events.extend(self.retry_after_reconnect());
                }
                events
            }
            Command::CancelFacebookLogin => self.on_facebook(|fb, _, model| fb.cancel_login(model)),
            Command::RefreshPages => {
                self.on_facebook(|fb, store, model| fb.refresh_pages(store, model))
            }
            Command::SetDefaultPage { page } => {
                self.on_facebook(|fb, store, model| fb.set_default_page(page, store, model))
            }
            Command::DisconnectFacebook => {
                self.on_facebook(|fb, store, model| fb.disconnect(store, model))
            }
            Command::RecordFetch(report) => self.record_fetch(report),
            Command::RecordTransform(report) => self.record_transform(report),
            Command::RetryJob(id) => self.retry_job(id),
            Command::SkipTransform(id) => self.skip_transform(id),
            Command::UpdateToolsAndRetry => self.update_tools_and_retry(),
            Command::ConnectionRestored => self.connection_restored(),
            Command::EditDescription { job, description } => {
                self.edit_description(job, description)
            }
            Command::ChoosePage { job, page } => self.choose_page(job, page),
            Command::SetPublishTime { job, at } => self.set_publish_time(job, at),
            Command::Publish(job) => self.publish(job, false),
            Command::PublishAnyway(job) => self.publish(job, true),
            Command::RecordPublish(report) => self.record_publish(report),
            Command::OpenPost(job) => self
                .job_index(job)
                .and_then(|i| self.model.queue[i].post.as_ref())
                .map(|post| Event::OpenBrowser {
                    url: post.link.clone(),
                })
                .into_iter()
                .collect(),
            Command::CheckLibrary => self.on_library(|lib, _, model| lib.check(model)),
            Command::SetLibraryFolder { folder } => {
                self.on_library(|lib, store, model| lib.set_folder(folder, store, model))
            }
            Command::SetLibraryCap { bytes } => {
                self.on_library(|lib, store, model| lib.set_cap(bytes, store, model))
            }
            Command::CleanUpLibrary => self.on_library(|lib, _, model| lib.plan_cleanup(model)),
            Command::ConfirmCleanup => self.on_library(|lib, _, model| lib.confirm_cleanup(model)),
            Command::CancelCleanup => {
                self.model.library.cleanup = None;
                vec![Event::LibraryChanged]
            }
            Command::RetryDue => Vec::new(),
            Command::MoveJob { job, to } => self.move_job(job, to),
            Command::MoveJobEarlier(job) => self.move_next_to(job, false),
            Command::MoveJobLater(job) => self.move_next_to(job, true),
            Command::CancelJob(job) => self.cancel_job(job),
            Command::RemoveJob(job) => self.remove_job(job),
            Command::SetChannel { handle } => self.save_settings(Settings {
                channel: Settings::handle(&handle),
                ..self.model.settings.clone()
            }),
            Command::SetNotifications { enabled } => self.save_settings(Settings {
                notifications: enabled,
                ..self.model.settings.clone()
            }),
            Command::SetTransformEnabled { name, enabled } => {
                let mut settings = self.model.settings.clone();
                settings.transforms_off.retain(|n| *n != name);
                if !enabled {
                    settings.transforms_off.push(name);
                }
                self.save_settings(settings)
            }
            Command::SetTransformReady { name, ready } => {
                self.transforms_not_ready.retain(|n| *n != name);
                if !ready {
                    self.transforms_not_ready.push(name);
                }
                self.start_next()
            }
            Command::SetTransformInstructions { name, instructions } => {
                let mut settings = self.model.settings.clone();
                match instructions.trim() {
                    "" => settings.instructions.remove(&name),
                    text => settings.instructions.insert(name, text.to_owned()),
                };
                self.save_settings(settings)
            }
        }
    }

    /// Runs a Library command; without a Library attached, does nothing.
    fn on_library(
        &mut self,
        run: impl FnOnce(&mut Library, &mut dyn Store, &mut ReadModel) -> Vec<Event>,
    ) -> Vec<Event> {
        let mut events = match &mut self.library {
            Some(library) => run(library, &mut self.store, &mut self.model),
            None => Vec::new(),
        };
        let last_recorded = self
            .model
            .stats_events
            .iter()
            .rev()
            .find_map(|e| match e.kind {
                StatsEventKind::LibraryMeasured { bytes } => Some(bytes),
                _ => None,
            });
        if let Some(bytes) = self.model.library.usage
            && last_recorded != Some(bytes)
        {
            events.extend(self.record(StatsEventKind::LibraryMeasured { bytes }));
        }
        events
    }

    /// Starts the first waiting Job in Queue order, unless one is running.
    /// Fetch also waits for the tools to be installed and not being updated.
    fn start_next(&mut self) -> Vec<Event> {
        let queue = &self.model.queue;
        if queue.iter().any(|j| j.status == JobStatus::Running) {
            return Vec::new();
        }
        let tools_ready = self.model.tools.ready() && !self.model.tools.is_running();
        let (offline, now) = (self.model.offline, self.clock.now());
        let can_start = |job: &Job| {
            job.status == JobStatus::Waiting
                && job.retry_at.is_none_or(|at| at <= now)
                && match job.stage {
                    Stage::Fetch => tools_ready && !offline,
                    Stage::Publish => !offline,
                    Stage::Transform(i) => self
                        .transforms
                        .get(i)
                        .is_none_or(|name| !self.transforms_not_ready.contains(name)),
                    _ => true,
                }
        };
        let Some(index) = queue.iter().position(can_start) else {
            return Vec::new();
        };
        let stage = queue[index].stage;
        let job = &mut self.model.queue[index];
        let id = job.id;
        let request = match stage {
            Stage::Fetch => Event::FetchRequested(FetchRequest {
                job: id,
                url: job.source_url.clone(),
            }),
            Stage::Transform(transform) => {
                let Some(info) = &job.info else {
                    // Can't happen: a Job only leaves Fetch with its info.
                    return Vec::new();
                };
                Event::TransformRequested(TransformRequest {
                    job: id,
                    index: transform,
                    input: TransformInput {
                        video_id: info.video_id.clone(),
                        file: info.file.clone(),
                        description: info.description.clone(),
                        language: info.language,
                        instructions: self
                            .transforms
                            .get(transform)
                            .and_then(|name| self.model.settings.instructions.get(name))
                            .cloned()
                            .unwrap_or_default(),
                    },
                })
            }
            Stage::Review => return Vec::new(),
            Stage::Publish => match self.publish_request(index, self.resume_phase(index)) {
                Ok(request) => {
                    let recovering = matches!(request.phase, PublishPhase::Recover(_));
                    self.recovering = recovering.then_some(id);
                    Event::PublishRequested(request)
                }
                Err(failure) => {
                    let mut events: Vec<Event> = self
                        .record_failure(index, FailureCategory::PublishNotReady)
                        .into_iter()
                        .collect();
                    events.extend(self.fail(index, failure));
                    return events;
                }
            },
        };
        if matches!(stage, Stage::Fetch | Stage::Publish) {
            let now = self.clock.now();
            self.started.insert(id, now);
        }
        let job = &mut self.model.queue[index];
        job.status = JobStatus::Running;
        job.failure = None;
        job.download = None;
        job.transform_progress = None;
        job.retry_at = None;
        let mut events = vec![Event::JobChanged(id)];
        events.extend(self.save(index));
        events.push(request);
        events
    }

    fn job_index(&self, id: JobId) -> Option<usize> {
        self.model.queue.iter().position(|j| j.id == id)
    }

    /// Saves the Job at `index`; a failure becomes an alert.
    fn save(&mut self, index: usize) -> Option<Event> {
        let error = self.store.update_job(&self.model.queue[index]).err()?;
        Some(self.alert(Failure::job_not_saved(error)))
    }

    fn alert(&mut self, failure: Failure) -> Event {
        self.model.alerts.push(failure.clone());
        Event::Failed(failure)
    }

    /// The Job at `index` finished its Stage: move it to the next one.
    fn advance(&mut self, index: usize) -> Vec<Event> {
        let off = &self.model.settings.transforms_off;
        let on = |i: &usize| !off.contains(&self.transforms[*i]);
        let job = &mut self.model.queue[index];
        let from = match job.stage {
            Stage::Fetch => 0,
            Stage::Transform(i) => i + 1,
            Stage::Review | Stage::Publish => usize::MAX,
        };
        if from != usize::MAX {
            job.stage = (from..self.transforms.len())
                .find(on)
                .map_or(Stage::Review, Stage::Transform);
        }
        job.download = None;
        job.transform_progress = None;
        job.status = if job.stage == Stage::Review {
            JobStatus::ReadyForReview
        } else {
            JobStatus::Waiting
        };
        let id = job.id;
        let ready = job.status == JobStatus::ReadyForReview;
        let mut events = vec![Event::JobChanged(id)];
        events.extend(self.save(index));
        if ready {
            events.push(Event::ReadyForReview(id));
            let body = self.video_line(index);
            self.show(
                NotificationKind::ReadyForReview,
                id,
                "Ready for Review".into(),
                body,
            );
        }
        events
    }

    /// A line about the Job at `index`'s video for a notification.
    fn video_line(&self, index: usize) -> String {
        let job = &self.model.queue[index];
        let first = job
            .info
            .as_ref()
            .and_then(|i| i.description.lines().find(|l| !l.trim().is_empty()))
            .map(str::trim);
        match first {
            Some(line) if line.chars().count() > 80 => {
                format!("{}…", line.chars().take(79).collect::<String>())
            }
            Some(line) => line.to_owned(),
            None => job.source_url.clone(),
        }
    }

    /// Shows a notification, if the Owner has them on.
    fn show(&mut self, kind: NotificationKind, job: JobId, title: String, body: String) {
        if !self.model.settings.notifications {
            return;
        }
        self.notifier.notify(&Notification {
            kind,
            job,
            title,
            body,
        });
    }

    /// The running Job at `index` failed its Stage.
    fn fail(&mut self, index: usize, failure: Failure) -> Vec<Event> {
        let job = &mut self.model.queue[index];
        job.status = JobStatus::Failed;
        job.download = None;
        job.transform_progress = None;
        job.failure = Some(failure.clone());
        if matches!(job.uploaded, Some(Uploaded::PageVideo { .. })) {
            // Not posted (or left to the Owner): a retry uploads it again. A
            // Reel keeps its upload, since a retry can always resume it.
            job.uploaded = None;
        }
        let id = job.id;
        let mut events = vec![Event::JobChanged(id)];
        events.extend(self.save(index));
        self.show(
            NotificationKind::Failed,
            id,
            failure.title.clone(),
            failure.cause.clone(),
        );
        events.push(self.alert(failure));
        events
    }

    /// The running Job's index, if `id` is it.
    fn running(&self, id: JobId) -> Option<usize> {
        self.job_index(id)
            .filter(|&i| self.model.queue[i].status == JobStatus::Running)
    }

    fn record_fetch(&mut self, report: FetchReport) -> Vec<Event> {
        let Some(index) = self.running(report.job) else {
            return Vec::new();
        };
        if self.model.queue[index].stage != Stage::Fetch {
            return Vec::new();
        }
        match report.step {
            FetchStep::Progress(progress) => {
                self.model.queue[index].download = Some(progress);
                vec![Event::JobChanged(report.job)]
            }
            FetchStep::Fetched(video) => {
                let short_link = matches!(self.model.queue[index].video, VideoRef::ShortLink(_));
                let same = VideoRef::VideoId(video.video_id.clone());
                if short_link && self.model.queue.iter().any(|j| j.video == same) {
                    return self.drop_duplicate(index);
                }
                let job = &mut self.model.queue[index];
                job.video = VideoRef::VideoId(video.video_id.clone());
                job.info = Some(video_info(video));
                let download = self.elapsed(report.job);
                let recorded = self.record(StatsEventKind::Fetched {
                    job: report.job,
                    download,
                });
                let mut events = Vec::new();
                let job = &self.model.queue[index];
                if let (Some(author), Some(channel)) =
                    (self.model.other_author(job), &self.model.settings.channel)
                {
                    let notice = Notice::NotFromChannel {
                        author: author.trim_start_matches('@').to_owned(),
                        channel: channel.clone(),
                    };
                    events.push(self.notify(notice));
                }
                events.extend(self.advance(index));
                events.extend(recorded);
                events.extend(self.on_library(|lib, _, model| lib.check(model)));
                events
            }
            FetchStep::Failed(error) if error.kind == FetchErrorKind::Offline => {
                self.wait_for_connection(index, Failure::fetch_failed(error))
            }
            FetchStep::Failed(error) => {
                let category = FailureCategory::of_fetch(error.kind);
                let mut events: Vec<Event> =
                    self.record_failure(index, category).into_iter().collect();
                events.extend(self.fail(index, Failure::fetch_failed(error)));
                events
            }
        }
    }

    fn record_transform(&mut self, report: TransformReport) -> Vec<Event> {
        let Some(index) = self.running(report.job) else {
            return Vec::new();
        };
        if self.model.queue[index].stage != Stage::Transform(report.index) {
            return Vec::new();
        }
        match report.step {
            TransformStep::Progress(progress) => {
                self.model.queue[index].transform_progress = Some(progress);
                vec![Event::JobChanged(report.job)]
            }
            TransformStep::Done(output) => {
                if let Some(info) = &mut self.model.queue[index].info {
                    if let Some(file) = output.file {
                        info.file = file;
                    }
                    if let Some(description) = output.description {
                        let fetched = std::mem::replace(&mut info.description, description);
                        info.original_description.get_or_insert(fetched);
                    }
                }
                self.advance(index)
            }
            TransformStep::Failed(error) => {
                let name = self
                    .transforms
                    .get(report.index)
                    .cloned()
                    .unwrap_or_else(|| "A Transform".to_owned());
                let mut events: Vec<Event> = self
                    .record_failure(index, FailureCategory::Transform)
                    .into_iter()
                    .collect();
                events.extend(self.fail(index, Failure::transform_failed(&name, error)));
                events
            }
        }
    }

    /// The running Job at `index` found the connection down: it waits, and
    /// so does every other fetch, until the connection is back.
    fn wait_for_connection(&mut self, index: usize, failure: Failure) -> Vec<Event> {
        let job = &mut self.model.queue[index];
        job.status = JobStatus::Waiting;
        job.download = None;
        job.transform_progress = None;
        job.failure = Some(failure.clone());
        let id = job.id;
        let mut events = vec![Event::JobChanged(id)];
        events.extend(self.save(index));
        events.push(self.alert(failure));
        if !self.model.offline {
            self.model.offline = true;
            events.push(Event::ConnectionLost);
        }
        events
    }

    fn connection_restored(&mut self) -> Vec<Event> {
        self.model.offline = false;
        let mut events = Vec::new();
        for index in 0..self.model.queue.len() {
            let job = &self.model.queue[index];
            let failure = job.failure.as_ref();
            let offline = failure.and_then(Failure::fetch_kind) == Some(FetchErrorKind::Offline)
                || failure.and_then(Failure::publish_kind) == Some(PublishErrorKind::Offline);
            if job.status == JobStatus::Waiting && offline {
                let id = job.id;
                self.model.queue[index].failure = None;
                events.push(Event::JobChanged(id));
                events.extend(self.save(index));
            }
        }
        events
    }

    fn retry_job(&mut self, id: JobId) -> Vec<Event> {
        let Some(index) = self.job_index(id) else {
            return Vec::new();
        };
        self.retry(index)
    }

    /// Puts the failed Job at `index` back in the Queue to run its failed
    /// Stage again; earlier Stages aren't redone.
    fn retry(&mut self, index: usize) -> Vec<Event> {
        let job = &mut self.model.queue[index];
        if !matches!(job.status, JobStatus::Failed | JobStatus::Cancelled) {
            return Vec::new();
        }
        job.status = JobStatus::Waiting;
        job.failure = None;
        let mut events = vec![Event::JobChanged(job.id)];
        events.extend(self.save(index));
        events
    }

    /// Moves a Job whose Transform failed on past that Transform.
    fn skip_transform(&mut self, id: JobId) -> Vec<Event> {
        let Some(index) = self.job_index(id) else {
            return Vec::new();
        };
        let job = &mut self.model.queue[index];
        if job.status != JobStatus::Failed || !matches!(job.stage, Stage::Transform(_)) {
            return Vec::new();
        }
        job.failure = None;
        self.advance(index)
    }

    /// Starts a tools update and retries every Job whose download tool
    /// broke. They wait in the Queue until the update has finished.
    fn update_tools_and_retry(&mut self) -> Vec<Event> {
        let mut events = self.start_tools(ToolsRun::Update);
        for index in 0..self.model.queue.len() {
            let kind = self.model.queue[index]
                .failure
                .as_ref()
                .and_then(Failure::fetch_kind);
            if kind == Some(FetchErrorKind::ToolBroken) {
                events.extend(self.retry(index));
            }
        }
        events
    }

    fn start_tools(&mut self, run: ToolsRun) -> Vec<Event> {
        if !self.model.tools.start(run) {
            return Vec::new();
        }
        vec![Event::ToolsRunRequested(run)]
    }

    fn record_tools(&mut self, report: ToolsReport) -> Vec<Event> {
        match self.model.tools.record(report) {
            Some(failure) => {
                self.model.alerts.push(failure.clone());
                vec![Event::ToolsChanged, Event::Failed(failure)]
            }
            None => vec![Event::ToolsChanged],
        }
    }

    /// Runs a Facebook command, turning its failure into an alert.
    fn on_facebook(
        &mut self,
        run: impl FnOnce(&mut Facebook, &mut dyn Store, &mut ReadModel) -> Result<Vec<Event>, Failure>,
    ) -> Vec<Event> {
        let result = match &mut self.facebook {
            Some(facebook) => run(facebook, &mut self.store, &mut self.model),
            None => Err(Failure::facebook_unavailable()),
        };
        result.unwrap_or_else(|failure| {
            self.model.alerts.push(failure.clone());
            vec![Event::Failed(failure)]
        })
    }

    fn add_links(&mut self, text: &str) -> Vec<Event> {
        let links = find_links(text);
        if links.is_empty() {
            return vec![self.notify(Notice::NoTikTokLink)];
        }
        let mut events = Vec::new();
        let mut jobs = Vec::new();
        for link in links {
            match link {
                FoundLink::ShortDrama { url } => {
                    events.push(self.notify(Notice::ShortDramaNotSupported { url }));
                }
                FoundLink::Video { video, url } => {
                    let in_queue = |j: &Job| j.video == video;
                    if self.model.queue.iter().any(in_queue) || jobs.iter().any(in_queue) {
                        events.push(self.notify(Notice::AlreadyInQueue { url }));
                        continue;
                    }
                    let id = JobId(self.next_id);
                    self.next_id += 1;
                    jobs.push(Job::new(id, video, url));
                    events.push(Event::JobAdded(id));
                }
            }
        }
        if jobs.is_empty() {
            return events;
        }
        if let Err(error) = self.store.append_jobs(&jobs) {
            let failure = Failure::queue_not_saved(error);
            self.model.alerts.push(failure.clone());
            events.retain(|e| !matches!(e, Event::JobAdded(_)));
            events.push(Event::Failed(failure));
            return events;
        }
        self.model.queue.extend(jobs);
        events
    }

    /// The Job at `index` is at Review, or failed to publish, so the Owner
    /// can still change it.
    fn reviewable(&self, id: JobId) -> Option<usize> {
        let index = self.job_index(id)?;
        self.model.queue[index].reviewable().then_some(index)
    }

    fn edit_description(&mut self, id: JobId, description: String) -> Vec<Event> {
        let Some(index) = self.reviewable(id) else {
            return Vec::new();
        };
        let Some(info) = &mut self.model.queue[index].info else {
            return Vec::new();
        };
        info.description = description;
        let mut events = vec![Event::JobChanged(id)];
        events.extend(self.save(index));
        events
    }

    fn choose_page(&mut self, id: JobId, page: PageId) -> Vec<Event> {
        let Some(index) = self.reviewable(id) else {
            return Vec::new();
        };
        if let Err(failure) = publishable_page(&page, &self.model) {
            return vec![self.alert(failure)];
        }
        let job = &mut self.model.queue[index];
        if job.page.as_ref() != Some(&page) {
            // The daily Reel limit is the old Page's.
            job.reel_limit_reached = false;
        }
        job.page = Some(page);
        let mut events = vec![Event::JobChanged(id)];
        events.extend(self.save(index));
        events
    }

    /// The Owner pressed Publish: the Job waits its turn to publish to its
    /// Page, which must be one the Owner can publish to. A duplicate of a
    /// History entry is held back unless `anyway`.
    fn publish(&mut self, id: JobId, anyway: bool) -> Vec<Event> {
        let Some(index) = self.reviewable(id) else {
            return Vec::new();
        };
        let job = &self.model.queue[index];
        let page = job
            .page
            .clone()
            .or_else(|| self.model.facebook.default_page.clone());
        let checked = match &page {
            _ if self.model.facebook.account.is_none() => Err(Failure::facebook_not_connected()),
            None => Err(Failure::no_page_chosen()),
            Some(page) => publishable_page(page, &self.model).map(|_| ()),
        };
        if let Err(failure) = checked.and_then(|()| self.check_publish_time(index)) {
            return vec![self.alert(failure)];
        }
        if !anyway && let Some(earlier) = self.model.duplicate_of(&self.model.queue[index]) {
            let failure = Failure::already_published(earlier);
            return vec![self.alert(failure)];
        }
        let job = &mut self.model.queue[index];
        job.page = page;
        job.stage = Stage::Publish;
        job.status = JobStatus::Waiting;
        job.failure = None;
        let mut events = vec![Event::JobChanged(id)];
        events.extend(self.save(index));
        events
    }

    /// How the Job at `index` carries on at Publish: from the start, or from
    /// what it uploaded before.
    fn resume_phase(&self, index: usize) -> PublishPhase {
        match &self.model.queue[index].uploaded {
            None => PublishPhase::Upload,
            Some(Uploaded::Reel(session)) => PublishPhase::Recover(session.clone()),
            Some(uploaded) => PublishPhase::Post(uploaded.clone()),
        }
    }

    /// The `phase` to do next for the Job at `index`, which is at Publish.
    fn publish_request(
        &mut self,
        index: usize,
        phase: PublishPhase,
    ) -> Result<PublishRequest, Failure> {
        let job = &self.model.queue[index];
        let (Some(page), Some(info)) = (job.page.clone(), job.info.clone()) else {
            return Err(Failure::no_page_chosen());
        };
        let id = job.id;
        let publish_at = job.publish_at;
        let post_type = match &phase {
            PublishPhase::Upload => job
                .post_plan()
                .map_or(PostType::Reel, |plan| plan.post_type),
            PublishPhase::Post(Uploaded::PageVideo { .. }) => PostType::PageVideo,
            _ => PostType::Reel,
        };
        if self.model.facebook.account.is_none() {
            let details = "No Facebook account is connected".to_owned();
            let page_name = self.page_name(index);
            return Err(Failure::publish(
                &page_name,
                PublishErrorKind::NotConnected,
                details,
            ));
        }
        // It may have waited in the Queue until its time was too soon. A
        // Reel already posted keeps its time.
        if !matches!(phase, PublishPhase::Recover(_)) {
            self.check_publish_time(index)?;
        }
        let Some(facebook) = &mut self.facebook else {
            return Err(Failure::facebook_unavailable());
        };
        let token = facebook.page_token(&page, &self.model)?;
        let uploader = match post_type {
            PostType::Reel => None,
            PostType::PageVideo if phase == PublishPhase::Upload => {
                Some(facebook.video_uploader()?)
            }
            PostType::PageVideo => None,
        };
        Ok(PublishRequest {
            job: id,
            page,
            token,
            post_type,
            file: info.file,
            description: info.description,
            uploader,
            publish_at,
            phase,
        })
    }

    fn record_publish(&mut self, report: PublishReport) -> Vec<Event> {
        let Some(index) = self.running(report.job) else {
            return Vec::new();
        };
        if self.model.queue[index].stage != Stage::Publish {
            return Vec::new();
        }
        match report.step {
            PublishStep::Started(_) => Vec::new(),
            PublishStep::Progress(progress) => {
                self.model.queue[index].upload = Some(progress);
                vec![Event::JobChanged(report.job)]
            }
            PublishStep::Published(post) => self.published(index, post),
            PublishStep::Uploaded(uploaded) => self.uploaded(index, uploaded),
            PublishStep::Failed(error)
                if error.kind == PublisherErrorKind::ReelLimitReached
                    && !self.model.queue[index].reel_limit_reached =>
            {
                self.fall_back_to_page_video(index)
            }
            PublishStep::Failed(error) => {
                let page_name = self.page_name(index);
                let job = &mut self.model.queue[index];
                job.upload = None;
                let posting_page_video = matches!(job.uploaded, Some(Uploaded::PageVideo { .. }));
                let kind = PublishErrorKind::from(error.kind);
                if kind != PublishErrorKind::Offline && self.recovering != Some(job.id) {
                    // Facebook answered with a refusal, so nothing was
                    // posted: a retry can start over. (While recovering, the
                    // error may be from asking whether it was posted.)
                    job.uploaded = None;
                }
                let category = FailureCategory::of_publish(error.kind);
                // Waiting for the connection isn't a failure, as with Fetch.
                let mut events: Vec<Event> = match kind {
                    PublishErrorKind::Offline if !posting_page_video => Vec::new(),
                    _ => self.record_failure(index, category).into_iter().collect(),
                };
                events.extend(match kind {
                    // The post may have gone through before the connection
                    // dropped, and a Page Video can't be checked: the Owner
                    // decides.
                    PublishErrorKind::Offline if posting_page_video => {
                        self.fail(index, Failure::post_unconfirmed(&page_name, error))
                    }
                    PublishErrorKind::Offline => {
                        self.wait_for_connection(index, Failure::publish_failed(&page_name, error))
                    }
                    PublishErrorKind::RateLimited => {
                        self.retry_later(index, Failure::publish_failed(&page_name, error))
                    }
                    _ => self.fail(index, Failure::publish_failed(&page_name, error)),
                });
                events
            }
        }
    }

    /// The Job at `index` uploaded its video. That is saved before anything
    /// is posted, then the post is asked for.
    fn uploaded(&mut self, index: usize, uploaded: Uploaded) -> Vec<Event> {
        self.model.queue[index].uploaded = Some(uploaded.clone());
        if let Err(error) = self.store.update_job(&self.model.queue[index]) {
            // Posting now could post twice after a quit.
            let mut events: Vec<Event> = self
                .record_failure(index, FailureCategory::PublishNotReady)
                .into_iter()
                .collect();
            events.extend(self.fail(index, Failure::job_not_saved(error)));
            return events;
        }
        match self.publish_request(index, PublishPhase::Post(uploaded)) {
            Ok(request) => vec![
                Event::JobChanged(self.model.queue[index].id),
                Event::PublishRequested(request),
            ],
            Err(failure) => {
                let mut events: Vec<Event> = self
                    .record_failure(index, FailureCategory::PublishNotReady)
                    .into_iter()
                    .collect();
                events.extend(self.fail(index, failure));
                events
            }
        }
    }

    /// Facebook asked to slow down: the Job at `index` waits, then retries.
    fn retry_later(&mut self, index: usize, failure: Failure) -> Vec<Event> {
        let at = self.clock.now() + PUBLISH_RETRY_DELAY;
        let job = &mut self.model.queue[index];
        job.status = JobStatus::Waiting;
        job.failure = Some(failure.clone());
        job.retry_at = Some(at);
        if matches!(job.uploaded, Some(Uploaded::PageVideo { .. })) {
            // Facebook refused the post, so it uploads again.
            job.uploaded = None;
        }
        let id = job.id;
        let mut events = vec![Event::JobChanged(id)];
        events.extend(self.save(index));
        events.push(self.alert(failure));
        events.push(Event::RetryLater { at });
        events
    }

    /// Facebook is connected again: Jobs that failed to publish for want of
    /// the connection retry.
    fn retry_after_reconnect(&mut self) -> Vec<Event> {
        let mut events = Vec::new();
        for index in 0..self.model.queue.len() {
            let job = &self.model.queue[index];
            let kind = job.failure.as_ref().and_then(Failure::publish_kind);
            if job.stage == Stage::Publish && kind.is_some_and(PublishErrorKind::needs_reconnect) {
                events.extend(self.retry(index));
            }
        }
        events
    }

    /// Facebook refused the Job at `index` as a Reel because its Page reached
    /// the daily Reel limit: tell the Owner, and publish it as a Page Video.
    fn fall_back_to_page_video(&mut self, index: usize) -> Vec<Event> {
        let page_name = self.page_name(index);
        let now = self.clock.now();
        let job = &mut self.model.queue[index];
        job.reel_limit_reached = true;
        if let Some(page) = job.page.clone() {
            self.model.reel_limits.insert(page, now);
        }
        let job = &mut self.model.queue[index];
        job.upload = None;
        // Facebook refused the Reel, so it was never posted.
        job.uploaded = None;
        let id = job.id;
        let mut events = vec![
            self.notify(Notice::ReelLimitReached { page_name }),
            Event::JobChanged(id),
        ];
        match self.publish_request(index, PublishPhase::Upload) {
            Ok(request) => events.push(Event::PublishRequested(request)),
            Err(failure) => {
                events.extend(self.record_failure(index, FailureCategory::PublishNotReady));
                events.extend(self.fail(index, failure));
            }
        }
        events
    }

    /// The name of the Page the Job at `index` publishes to.
    fn page_name(&self, index: usize) -> String {
        let job = &self.model.queue[index];
        match (self.model.target_page(job), &job.page) {
            (Some(page), _) => page.name.clone(),
            (None, Some(id)) => id.0.clone(),
            (None, None) => "your Page".to_owned(),
        }
    }

    /// The Job at `index` is on its Page: it's done, and goes into History.
    fn published(&mut self, index: usize, post: crate::PublishedPost) -> Vec<Event> {
        let page_name = self.page_name(index);
        let job = &mut self.model.queue[index];
        job.status = JobStatus::Published;
        job.upload = None;
        job.failure = None;
        job.uploaded = None;
        job.post = Some(post.clone());
        let id = job.id;
        let entry = HistoryEntry {
            job: id,
            video_id: job
                .info
                .as_ref()
                .map(|i| i.video_id.clone())
                .unwrap_or_default(),
            source_url: job.source_url.clone(),
            page: job.page.clone().unwrap_or(PageId(String::new())),
            page_name,
            post,
        };
        let mut events = vec![Event::JobChanged(id)];
        events.extend(self.save(index));
        let upload = self.elapsed(id);
        events.extend(self.record(StatsEventKind::Published {
            job: id,
            post_type: entry.post.post_type,
            upload,
        }));
        if entry.post.scheduled {
            events.extend(self.record(StatsEventKind::Scheduled { job: id }));
        }
        match self.store.append_history(&entry) {
            Ok(()) => self.model.history.push(entry),
            Err(error) => events.push(self.alert(Failure::history_not_saved(error))),
        }
        events.push(Event::Published(id));
        let title = match self.model.queue[index].post.as_ref() {
            Some(post) if post.scheduled => format!("Scheduled on {}", self.page_name(index)),
            _ => format!("Published to {}", self.page_name(index)),
        };
        let body = self.video_line(index);
        self.show(NotificationKind::Published, id, title, body);
        events
    }

    /// Moves the waiting Job `id` to index `to` in the Queue.
    fn move_job(&mut self, id: JobId, to: usize) -> Vec<Event> {
        let Some(from) = self.waiting(id) else {
            return Vec::new();
        };
        let to = to.min(self.model.queue.len() - 1);
        if from == to {
            return Vec::new();
        }
        let before = self.model.queue.clone();
        let job = self.model.queue.remove(from);
        self.model.queue.insert(to, job);
        self.save_order(before)
    }

    /// Swaps the waiting Job `id` with the Job just after it (`later`) or
    /// just before it, if that one is waiting too.
    fn move_next_to(&mut self, id: JobId, later: bool) -> Vec<Event> {
        let Some(from) = self.waiting(id) else {
            return Vec::new();
        };
        let neighbour = if later {
            Some(from + 1).filter(|&i| i < self.model.queue.len())
        } else {
            from.checked_sub(1)
        };
        let Some(other) = neighbour else {
            return Vec::new();
        };
        if self.model.queue[other].status != JobStatus::Waiting {
            return Vec::new();
        }
        let before = self.model.queue.clone();
        self.model.queue.swap(from, other);
        self.save_order(before)
    }

    /// The index of `id` if it's waiting its turn.
    fn waiting(&self, id: JobId) -> Option<usize> {
        self.job_index(id)
            .filter(|&i| self.model.queue[i].status == JobStatus::Waiting)
    }

    /// Saves the Queue's new order, or puts back the `before` order and
    /// alerts if it can't be saved.
    fn save_order(&mut self, before: Vec<Job>) -> Vec<Event> {
        let order: Vec<JobId> = self.model.queue.iter().map(|j| j.id).collect();
        match self.store.save_queue_order(&order) {
            Ok(()) => vec![Event::QueueReordered],
            Err(error) => {
                self.model.queue = before;
                vec![self.alert(Failure::queue_order_not_saved(error))]
            }
        }
    }

    /// Stops a waiting or running Job. A Job waiting to publish with nothing
    /// uploaded goes back to Review instead, so it never publishes without
    /// the Owner pressing Publish again.
    fn cancel_job(&mut self, id: JobId) -> Vec<Event> {
        let Some(index) = self.job_index(id) else {
            return Vec::new();
        };
        let job = &mut self.model.queue[index];
        match (job.stage, job.status) {
            (Stage::Publish, JobStatus::Running) => {
                return vec![self.notify(Notice::PublishCantBeCancelled)];
            }
            (Stage::Publish, JobStatus::Waiting) if job.uploaded.is_none() => {
                job.stage = Stage::Review;
                job.status = JobStatus::ReadyForReview;
            }
            (_, JobStatus::Waiting | JobStatus::Running) => job.status = JobStatus::Cancelled,
            _ => return Vec::new(),
        }
        job.failure = None;
        job.download = None;
        job.transform_progress = None;
        job.upload = None;
        job.retry_at = None;
        self.started.remove(&id);
        if self.recovering == Some(id) {
            self.recovering = None;
        }
        let mut events = vec![Event::JobChanged(id), Event::JobCancelled(id)];
        events.extend(self.save(index));
        events
    }

    /// Takes a Job out of the Queue, cancelling it first if it's running.
    /// The short link of the Job at `index` led to a video already in the
    /// Queue: say so, and keep only the one already there.
    fn drop_duplicate(&mut self, index: usize) -> Vec<Event> {
        let (id, url) = {
            let job = &self.model.queue[index];
            (job.id, job.source_url.clone())
        };
        let mut events = vec![self.notify(Notice::AlreadyInQueue { url })];
        if let Err(error) = self.store.remove_job(id) {
            events.push(self.alert(Failure::queue_order_not_saved(error)));
        }
        let job = self.model.queue.remove(index);
        self.started.remove(&id);
        events.push(Event::JobRemoved(id));
        // Its video's files go too, unless another Job has the same video.
        let video_id = match (&job.info, &job.video) {
            (Some(info), _) => Some(info.video_id.clone()),
            (None, VideoRef::VideoId(video_id)) => Some(video_id.clone()),
            (None, VideoRef::ShortLink(_)) => None,
        };
        if let Some(video_id) = video_id {
            let shared = self.model.queue.iter().any(|j| {
                j.video == VideoRef::VideoId(video_id.clone())
                    || j.info.as_ref().is_some_and(|i| i.video_id == video_id)
            });
            if !shared {
                events.extend(self.on_library(|lib, _, model| lib.delete_video(&video_id, model)));
                events.push(Event::VideoRemoved(video_id));
            }
        }
        events
    }

    fn remove_job(&mut self, id: JobId) -> Vec<Event> {
        let Some(index) = self.job_index(id) else {
            return Vec::new();
        };
        let mut events = Vec::new();
        if self.model.queue[index].status == JobStatus::Running {
            events = self.cancel_job(id);
            if self.model.queue[index].status == JobStatus::Running {
                return events;
            }
        }
        if let Err(error) = self.store.remove_job(id) {
            events.push(self.alert(Failure::queue_order_not_saved(error)));
            return events;
        }
        let job = self.model.queue.remove(index);
        self.started.remove(&id);
        events.push(Event::JobRemoved(id));
        // Its video's files go too, unless another Job has the same video.
        let video_id = match (&job.info, &job.video) {
            (Some(info), _) => Some(info.video_id.clone()),
            (None, VideoRef::VideoId(video_id)) => Some(video_id.clone()),
            (None, VideoRef::ShortLink(_)) => None,
        };
        if let Some(video_id) = video_id {
            let shared = self.model.queue.iter().any(|j| {
                j.video == VideoRef::VideoId(video_id.clone())
                    || j.info.as_ref().is_some_and(|i| i.video_id == video_id)
            });
            if !shared {
                events.extend(self.on_library(|lib, _, model| lib.delete_video(&video_id, model)));
                events.push(Event::VideoRemoved(video_id));
            }
        }
        events
    }

    fn save_settings(&mut self, settings: Settings) -> Vec<Event> {
        if settings == self.model.settings {
            return Vec::new();
        }
        match self.store.save_settings(&settings) {
            Ok(()) => {
                self.model.settings = settings;
                vec![Event::SettingsChanged]
            }
            Err(error) => vec![self.alert(Failure::settings_not_saved(error))],
        }
    }

    fn notify(&mut self, notice: Notice) -> Event {
        self.model.notices.push(notice.clone());
        Event::Notice(notice)
    }
}

fn video_info(video: FetchedVideo) -> VideoInfo {
    let language = Language::detect(if video.description.is_empty() {
        &video.title
    } else {
        &video.description
    });
    VideoInfo {
        video_id: video.video_id,
        author: video.author,
        description: if video.description.is_empty() {
            video.title
        } else {
            video.description
        },
        original_description: None,
        duration: video.duration,
        width: video.width,
        height: video.height,
        size: video.size,
        language,
        file: video.file,
        poster: video.poster,
    }
}
