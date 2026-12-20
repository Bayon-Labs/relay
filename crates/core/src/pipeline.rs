use crate::facebook::Facebook;
use crate::link::{FoundLink, find_links};
use crate::tools::{ToolsReport, ToolsRun, ToolsStatus};
use crate::{
    FacebookModel, Failure, Job, JobId, JobStatus, Notice, PageId, Publisher, Secrets, Stage, Store,
};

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
}

/// The pipeline core. Send it [`Command`]s with [`Pipeline::execute`], which
/// returns the [`Event`]s they caused, and render [`Pipeline::read_model`].
pub struct Pipeline<S: Store> {
    store: S,
    model: ReadModel,
    next_id: u64,
    facebook: Option<Facebook>,
}

impl<S: Store> Pipeline<S> {
    /// Opens the pipeline, restoring the saved Queue from `store`.
    pub fn open(mut store: S) -> Result<Self, Failure> {
        let queue = store.load_queue().map_err(Failure::queue_not_loaded)?;
        let next_id = queue.iter().map(|j| j.id.0).max().unwrap_or(0) + 1;
        Ok(Self {
            store,
            model: ReadModel {
                queue,
                notices: Vec::new(),
                alerts: Vec::new(),
                tools: ToolsStatus::default(),
                facebook: FacebookModel::default(),
            },
            next_id,
            facebook: None,
        })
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

    pub fn read_model(&self) -> &ReadModel {
        &self.model
    }

    pub fn execute(&mut self, command: Command) -> Vec<Event> {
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
                self.on_facebook(|fb, store, model| fb.finish_login(&redirect_url, store, model))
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
        }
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
                    jobs.push(Job {
                        id,
                        video,
                        source_url: url,
                        stage: Stage::Fetch,
                        status: JobStatus::Waiting,
                    });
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

    fn notify(&mut self, notice: Notice) -> Event {
        self.model.notices.push(notice.clone());
        Event::Notice(notice)
    }
}
