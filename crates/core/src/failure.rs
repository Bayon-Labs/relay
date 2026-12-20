use crate::fetch::{FetchError, FetchErrorKind};
use crate::tools::{FailedStep, Tool, ToolsError, ToolsErrorKind};
use crate::transform::TransformError;
use std::time::SystemTime;

use crate::schedule::{ScheduleProblem, ScheduleWindow};
use crate::{
    HistoryEntry, PostType, PublishErrorKind, PublisherError, PublisherErrorKind, SecretsError,
    StoreError,
};

/// A failure the Owner can see: a plain-language title, the likely cause and
/// the primary action, with the raw error kept for "Show details".
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Failure {
    pub title: String,
    pub cause: String,
    pub action: String,
    /// Which category of failure this is: banners group by it, and the
    /// pipeline decides from it whether a Job waits or retries by itself.
    pub kind: FailureKind,
    /// The raw technical error, shown only under "Show details".
    pub details: String,
}

/// The category of a [`Failure`], kept alongside its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FailureKind {
    Fetch(FetchErrorKind),
    Publish(PublishErrorKind),
    Other,
}

impl FailureKind {
    /// A stable code, for saving.
    pub fn code(self) -> String {
        match self {
            FailureKind::Fetch(kind) => format!("fetch:{}", kind.code()),
            FailureKind::Publish(kind) => format!("publish:{}", kind.code()),
            FailureKind::Other => "other".to_owned(),
        }
    }

    /// The kind saved as `code`; anything unknown is [`FailureKind::Other`].
    pub fn from_code(code: &str) -> Self {
        let fetch = |c: &str| FetchErrorKind::ALL.into_iter().find(|k| k.code() == c);
        let publish = |c: &str| PublishErrorKind::ALL.into_iter().find(|k| k.code() == c);
        match code.split_once(':') {
            Some(("fetch", c)) => fetch(c).map_or(FailureKind::Other, FailureKind::Fetch),
            Some(("publish", c)) => publish(c).map_or(FailureKind::Other, FailureKind::Publish),
            _ => FailureKind::Other,
        }
    }

    /// The primary action a banner of this kind offers.
    pub fn banner_action(self) -> BannerAction {
        match self {
            FailureKind::Publish(PublishErrorKind::Offline | PublishErrorKind::RateLimited)
            | FailureKind::Fetch(FetchErrorKind::Offline) => BannerAction::None,
            FailureKind::Publish(PublishErrorKind::NotConnected) => BannerAction::ConnectFacebook,
            FailureKind::Publish(kind) if kind.needs_reconnect() => BannerAction::ReconnectFacebook,
            FailureKind::Fetch(FetchErrorKind::ToolBroken) => BannerAction::UpdateToolsAndRetry,
            _ => BannerAction::Retry,
        }
    }
}

/// The button a failure banner offers. The app only renders it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BannerAction {
    /// Nothing to press: the Jobs carry on by themselves.
    None,
    /// Open Settings to connect Facebook; the Jobs retry once connected.
    ConnectFacebook,
    /// Open Settings to log in again; the Jobs retry once connected.
    ReconnectFacebook,
    /// Send [`crate::Command::UpdateToolsAndRetry`].
    UpdateToolsAndRetry,
    /// Send [`crate::Command::RetryJob`] for each of the banner's Jobs.
    Retry,
}

impl BannerAction {
    /// The button's label, if there is a button.
    pub fn label(self) -> Option<&'static str> {
        match self {
            BannerAction::None => None,
            BannerAction::ConnectFacebook => Some("Connect Facebook"),
            BannerAction::ReconnectFacebook => Some("Reconnect Facebook"),
            BannerAction::UpdateToolsAndRetry => Some("Update tools & retry"),
            BannerAction::Retry => Some("Retry"),
        }
    }
}

impl Failure {
    pub(crate) fn queue_not_loaded(error: StoreError) -> Self {
        Self {
            title: "Couldn't load the Queue".into(),
            cause: "vidpipe's saved data couldn't be read. The file may be damaged, \
                    or the disk may be full or unavailable."
                .into(),
            action: "Quit and reopen vidpipe".into(),
            kind: FailureKind::Other,
            details: error.details,
        }
    }

    pub(crate) fn queue_not_saved(error: StoreError) -> Self {
        Self {
            title: "Couldn't save the Queue".into(),
            cause: "The links weren't added because vidpipe couldn't write its saved data. \
                    The disk may be full or unavailable."
                .into(),
            action: "Free up disk space, then paste the links again".into(),
            kind: FailureKind::Other,
            details: error.details,
        }
    }

    pub(crate) fn queue_order_not_saved(error: StoreError) -> Self {
        Self {
            title: "Couldn't change the Queue".into(),
            cause: "vidpipe couldn't write its saved data, so the Queue was left as it was. \
                    The disk may be full or unavailable."
                .into(),
            action: "Free up disk space, then try again".into(),
            kind: FailureKind::Other,
            details: error.details,
        }
    }

    pub(crate) fn settings_not_loaded(error: StoreError) -> Self {
        Self {
            title: "Couldn't load your settings".into(),
            cause: "vidpipe couldn't read its saved data, so the Channel and notification \
                    settings are back to their defaults for now."
                .into(),
            action: "Quit and reopen vidpipe; if it keeps happening, check the disk".into(),
            kind: FailureKind::Other,
            details: error.details,
        }
    }

    pub(crate) fn settings_not_saved(error: StoreError) -> Self {
        Self {
            title: "Couldn't save your settings".into(),
            cause: "vidpipe couldn't write its saved data, so the change wasn't kept. \
                    The disk may be full or unavailable."
                .into(),
            action: "Free up disk space, then change the setting again".into(),
            kind: FailureKind::Other,
            details: error.details,
        }
    }

    pub(crate) fn job_not_saved(error: StoreError) -> Self {
        Self {
            title: "Couldn't save a Job's progress".into(),
            cause: "vidpipe couldn't write its saved data, so after a relaunch this Job \
                    may repeat a Stage it already finished. The disk may be full or unavailable."
                .into(),
            action: "Free up disk space".into(),
            kind: FailureKind::Other,
            details: error.details,
        }
    }

    /// A Fetch failed, in plain language by category.
    pub(crate) fn fetch_failed(error: FetchError) -> Self {
        let (title, cause, action) = fetch_message(error.kind);
        Self {
            title: title.into(),
            cause: cause.into(),
            action: action.into(),
            kind: FailureKind::Fetch(error.kind),
            details: error.details,
        }
    }

    /// The Fetch failure category this is, if it is one.
    pub fn fetch_kind(&self) -> Option<FetchErrorKind> {
        match self.kind {
            FailureKind::Fetch(kind) => Some(kind),
            _ => None,
        }
    }

    pub(crate) fn transform_failed(name: &str, error: TransformError) -> Self {
        Self {
            title: format!("{name} failed"),
            cause: format!("The {name} Transform couldn't finish this video."),
            action: "Retry".into(),
            kind: FailureKind::Other,
            details: error.details,
        }
    }

    /// A tools run failed. Every one of these offers Retry.
    pub(crate) fn tools(tool: Tool, step: &FailedStep, error: ToolsError) -> Self {
        let name = tool.name();
        let reason = match error.kind {
            ToolsErrorKind::Offline => "vidpipe couldn't reach the download server. \
                                        Your internet connection may be down."
                .to_owned(),
            ToolsErrorKind::Download => "The download server returned an error or the \
                                         download was cut short. The server may be busy."
                .to_owned(),
            ToolsErrorKind::Disk => "vidpipe couldn't write to its support folder. \
                                     The disk may be full or unavailable."
                .to_owned(),
            ToolsErrorKind::Broken => format!(
                "The downloaded {name} didn't run. The download may be damaged, \
                 or macOS may have blocked it."
            ),
        };
        let action = match error.kind {
            ToolsErrorKind::Offline => "Check your internet connection, then retry",
            ToolsErrorKind::Disk => "Free up disk space, then retry",
            ToolsErrorKind::Download | ToolsErrorKind::Broken => "Retry",
        };
        let (title, cause) = match step {
            FailedStep::Install => (
                format!("Couldn't install {name}"),
                format!("vidpipe needs {name} to fetch videos. {reason}"),
            ),
            FailedStep::Update { installed } => (
                format!("Couldn't update {name}"),
                format!("{reason} {name} {installed} is still installed and in use."),
            ),
            FailedStep::Check => (
                "Couldn't check for tool updates".to_owned(),
                format!("{reason} The installed {name} still works."),
            ),
        };
        Self {
            title,
            cause,
            action: action.to_owned(),
            kind: FailureKind::Other,
            details: error.details,
        }
    }

    pub(crate) fn facebook_unavailable() -> Self {
        Self {
            title: "Facebook isn't available".into(),
            cause: "vidpipe started without its Facebook connection.".into(),
            action: "Quit and reopen vidpipe".into(),
            kind: FailureKind::Other,
            details: "Pipeline opened without Facebook ports".into(),
        }
    }

    pub(crate) fn app_id_invalid() -> Self {
        Self {
            title: "That App ID doesn't look right".into(),
            cause: "A Facebook App ID is a number, such as 1234567890123456.".into(),
            action: "Copy the App ID from your app's Settings > Basic page on \
                     developers.facebook.com"
                .into(),
            kind: FailureKind::Other,
            details: String::new(),
        }
    }

    pub(crate) fn app_secret_missing() -> Self {
        Self {
            title: "The App Secret is missing".into(),
            cause: "vidpipe needs your app's App Secret to finish the Facebook login.".into(),
            action: "Copy the App Secret from your app's Settings > Basic page on \
                     developers.facebook.com"
                .into(),
            kind: FailureKind::Other,
            details: String::new(),
        }
    }

    pub(crate) fn app_not_set_up() -> Self {
        Self {
            title: "Add your Facebook app before connecting".into(),
            cause: "vidpipe logs in through your own Facebook developer app, \
                    and its App ID and App Secret aren't saved yet."
                .into(),
            action: "Follow the setup steps in Settings > Facebook, then save the App ID \
                     and App Secret"
                .into(),
            kind: FailureKind::Other,
            details: String::new(),
        }
    }

    pub(crate) fn keychain_not_saved(error: SecretsError) -> Self {
        Self {
            title: "Couldn't save to the Keychain".into(),
            cause: "macOS didn't let vidpipe save to your Keychain. \
                    The Keychain may be locked, or access was denied."
                .into(),
            action: "Unlock your Keychain, allow vidpipe access, then try again".into(),
            kind: FailureKind::Other,
            details: error.details,
        }
    }

    pub(crate) fn keychain_not_read(error: SecretsError) -> Self {
        Self {
            title: "Couldn't read from the Keychain".into(),
            cause: "macOS didn't let vidpipe read its saved Facebook details. \
                    The Keychain may be locked, or access was denied."
                .into(),
            action: "Unlock your Keychain, allow vidpipe access, then try again".into(),
            kind: FailureKind::Other,
            details: error.details,
        }
    }

    pub(crate) fn login_not_finished(cause: &str, details: String) -> Self {
        Self {
            title: "Facebook login didn't finish".into(),
            cause: cause.into(),
            action: "Click Connect Facebook to try again".into(),
            kind: FailureKind::Other,
            details,
        }
    }

    /// The loopback redirect the Facebook login returns to couldn't listen.
    pub fn login_port_unavailable(port: u16, details: String) -> Self {
        Self {
            title: "Couldn't start the Facebook login".into(),
            cause: format!(
                "vidpipe listens on port {port} for the browser to come back from Facebook, \
                 and another app is using that port."
            ),
            action: "Quit the other app, or restart your Mac, then try again".into(),
            kind: FailureKind::Other,
            details,
        }
    }

    /// The browser didn't come back from the Facebook login in time.
    pub fn login_timed_out() -> Self {
        Self::login_not_finished(
            "The browser didn't come back from Facebook in time.",
            "timed out waiting for the loopback redirect".into(),
        )
    }

    /// The Facebook login was stopped before the browser came back.
    pub fn login_cancelled() -> Self {
        Self::login_not_finished(
            "The login was stopped before the browser came back.",
            "loopback redirect cancelled".into(),
        )
    }

    /// The loopback redirect failed while waiting for the browser.
    pub fn login_redirect_failed(details: String) -> Self {
        Self::login_not_finished(
            "vidpipe couldn't receive the browser's answer from Facebook.",
            details,
        )
    }

    /// vidpipe's saved data at `path` couldn't be opened at launch.
    pub fn store_not_opened(path: &std::path::Path, error: StoreError) -> Self {
        Self {
            title: "Couldn't open vidpipe's saved data".into(),
            cause: format!("The database at {} couldn't be opened.", path.display()),
            action: "Quit and reopen vidpipe".into(),
            kind: FailureKind::Other,
            details: error.details,
        }
    }

    pub(crate) fn facebook_not_loaded(error: StoreError) -> Self {
        Self {
            title: "Couldn't load the Facebook connection".into(),
            cause: "vidpipe's saved data couldn't be read, so your Pages aren't shown.".into(),
            action: "Quit and reopen vidpipe".into(),
            kind: FailureKind::Other,
            details: error.details,
        }
    }

    pub(crate) fn facebook_not_saved(error: StoreError) -> Self {
        Self {
            title: "Couldn't save the Facebook connection".into(),
            cause: "vidpipe couldn't write its saved data. The disk may be full or unavailable."
                .into(),
            action: "Free up disk space, then try again".into(),
            kind: FailureKind::Other,
            details: error.details,
        }
    }

    /// A Facebook failure, in plain language by kind.
    pub(crate) fn from_publisher(error: PublisherError) -> Self {
        let (title, cause, action) = match error.kind {
            PublisherErrorKind::Network => (
                "Couldn't reach Facebook",
                "Your Mac may be offline, or Facebook may be having problems.",
                "Check your internet connection, then try again",
            ),
            PublisherErrorKind::InvalidApp => (
                "Facebook didn't accept your app",
                "The App ID or App Secret saved in Settings doesn't match your developer app.",
                "Copy both again from your app's Settings > Basic page, save them, \
                 then connect again",
            ),
            PublisherErrorKind::InvalidToken => (
                "Your Facebook connection has expired",
                LOGIN_ENDED,
                "Click Connect Facebook to log in again",
            ),
            PublisherErrorKind::PermissionMissing => (
                "vidpipe is missing a Facebook permission",
                "A permission vidpipe needs (pages_show_list, pages_read_engagement or \
                 pages_manage_posts) was turned off during login.",
                "Click Connect Facebook and allow every permission vidpipe asks for",
            ),
            PublisherErrorKind::RateLimited => (
                SLOW_DOWN,
                "Too many requests were made to Facebook in a short time.",
                "Wait a few minutes, then try again",
            ),
            PublisherErrorKind::ReelLimitReached => {
                publish_message(PublishErrorKind::ReelDailyLimit)
            }
            PublisherErrorKind::VideoRejected => (
                "Facebook rejected the video",
                "Facebook didn't accept this video.",
                "Check Show details for Facebook's reason",
            ),
            PublisherErrorKind::Other => (
                "Facebook reported a problem",
                "Facebook refused the request.",
                "Try again. If it keeps happening, check Show details",
            ),
        };
        Self {
            title: title.into(),
            cause: cause.into(),
            action: action.into(),
            kind: FailureKind::Other,
            details: error.details,
        }
    }

    /// Publishing to `page_name` failed, in plain language by category.
    pub(crate) fn publish_failed(page_name: &str, error: PublisherError) -> Self {
        Self::publish(page_name, error.kind.into(), error.details)
    }

    pub(crate) fn publish(page_name: &str, kind: PublishErrorKind, details: String) -> Self {
        let (title, cause, action) = publish_message(kind);
        Self {
            title: title.replace("{page}", page_name),
            cause: cause.into(),
            action: action.into(),
            kind: FailureKind::Publish(kind),
            details,
        }
    }

    pub(crate) fn stats_not_loaded(error: StoreError) -> Self {
        Self {
            title: "Couldn't load Stats".into(),
            cause: "vidpipe couldn't read its recorded Stats, so the Stats view is empty \
                    for now. Your Queue and History aren't affected."
                .into(),
            action: "Quit and reopen vidpipe".into(),
            kind: FailureKind::Other,
            details: error.details,
        }
    }

    pub(crate) fn stats_not_saved(error: StoreError) -> Self {
        Self {
            title: "Couldn't save Stats".into(),
            cause: "vidpipe couldn't record this step for the Stats view, so Stats will \
                    miss it. The Job itself goes on. The disk may be full or unavailable."
                .into(),
            action: "Free up disk space".into(),
            kind: FailureKind::Other,
            details: error.details,
        }
    }

    /// The publish failure category this is, if it is one.
    pub fn publish_kind(&self) -> Option<PublishErrorKind> {
        match self.kind {
            FailureKind::Publish(kind) => Some(kind),
            _ => None,
        }
    }

    /// vidpipe quit while a Page Video was being posted, so it may be on the
    /// Page already. It's never posted again without the Owner.
    pub(crate) fn publish_interrupted() -> Self {
        Self {
            title: "Publishing was interrupted".into(),
            cause: "vidpipe quit while Facebook was posting the video, so it may already be \
                    on your Page."
                .into(),
            action: "Check your Page, then click Retry only if the video isn't there".into(),
            kind: FailureKind::Other,
            details: String::new(),
        }
    }

    /// The connection dropped while a Page Video was being posted.
    pub(crate) fn post_unconfirmed(page_name: &str, error: PublisherError) -> Self {
        Self {
            title: format!("Couldn't confirm the post on {page_name}"),
            cause: "The connection dropped while Facebook was posting the video, so it may \
                    already be on your Page."
                .into(),
            action: "Check your Page, then click Retry only if the video isn't there".into(),
            kind: FailureKind::Other,
            details: error.details,
        }
    }

    pub(crate) fn no_page_chosen() -> Self {
        Self {
            title: "Choose a Page first".into(),
            cause: "This Job has no Page to publish to, and no Default Page is set.".into(),
            action: "Choose a Page for this Job, then click Publish".into(),
            kind: FailureKind::Other,
            details: String::new(),
        }
    }

    pub(crate) fn history_not_saved(error: StoreError) -> Self {
        Self {
            title: "Couldn't save to History".into(),
            cause: "The video was published, but vidpipe couldn't write it to History on \
                    your Mac. The disk may be full or not writable."
                .into(),
            action: "Free up some disk space. The post link is still on the Job".into(),
            kind: FailureKind::Other,
            details: error.details,
        }
    }

    /// A scheduled time is outside the window Facebook accepts.
    pub(crate) fn schedule_outside_window(
        problem: ScheduleProblem,
        post_type: PostType,
        at: SystemTime,
        window: &ScheduleWindow,
    ) -> Self {
        let kind = post_type.name();
        let (title, cause, action) = match (problem, post_type) {
            (ScheduleProblem::TooSoon, _) => (
                "That time is too soon for Facebook",
                format!(
                    "Facebook only schedules a {kind} at least 10 minutes ahead, and vidpipe \
                     keeps 5 more minutes for the upload."
                ),
                "Pick a time at least 15 minutes from now, or Publish now",
            ),
            (ScheduleProblem::TooLate, PostType::Reel) => (
                "That time is too far ahead for Facebook",
                "Facebook only schedules a Reel up to 29 days ahead.".to_owned(),
                "Pick a time within the next 29 days",
            ),
            (ScheduleProblem::TooLate, PostType::PageVideo) => (
                "That time is too far ahead for Facebook",
                "Facebook only schedules a Page Video up to 6 months ahead.".to_owned(),
                "Pick a time within the next 180 days",
            ),
        };
        let secs = |t: SystemTime| {
            t.duration_since(SystemTime::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0)
        };
        Self {
            title: title.into(),
            cause,
            action: action.into(),
            kind: FailureKind::Other,
            details: format!(
                "{kind} scheduled_publish_time {} is outside {}..={} (Unix seconds)",
                secs(at),
                secs(window.earliest),
                secs(window.latest)
            ),
        }
    }

    /// Publishing would post a video its Page already has.
    pub(crate) fn already_published(earlier: &HistoryEntry) -> Self {
        let page = &earlier.page_name;
        Self {
            title: format!("Already published to {page}"),
            cause: format!(
                "This TikTok video is already on {page}. Publishing it again makes a second post."
            ),
            action: "Choose another Page, or press Post anyway to publish it again".into(),
            kind: FailureKind::Other,
            details: format!(
                "TikTok video {} was published to Page {} ({}) as {}",
                earlier.video_id, earlier.page.0, page, earlier.post.link
            ),
        }
    }

    pub(crate) fn history_not_loaded(error: StoreError) -> Self {
        Self {
            title: "Couldn't load History".into(),
            cause: "vidpipe couldn't read its saved History from your Mac.".into(),
            action: "Quit and reopen vidpipe. If it keeps happening, check Show details".into(),
            kind: FailureKind::Other,
            details: error.details,
        }
    }

    pub(crate) fn facebook_not_connected() -> Self {
        Self {
            title: "Facebook isn't connected".into(),
            cause: "vidpipe needs to be connected to your Facebook account to list your Pages."
                .into(),
            action: "Click Connect Facebook".into(),
            kind: FailureKind::Other,
            details: String::new(),
        }
    }

    pub(crate) fn page_not_listed() -> Self {
        Self {
            title: "That Page isn't listed".into(),
            cause: "The Page isn't one of the Pages Facebook lists for your account.".into(),
            action: "Click Refresh Pages, then choose again".into(),
            kind: FailureKind::Other,
            details: String::new(),
        }
    }

    pub(crate) fn page_unavailable(page_name: &str, reason: &str) -> Self {
        Self {
            title: format!("Can't publish to {page_name}"),
            cause: reason.into(),
            action: "Choose another Page".into(),
            kind: FailureKind::Other,
            details: String::new(),
        }
    }

    pub(crate) fn keychain_not_deleted(error: SecretsError) -> Self {
        Self {
            title: "Couldn't remove the Facebook login from the Keychain".into(),
            cause: "macOS didn't let vidpipe change your Keychain, so you're still connected. \
                    The Keychain may be locked, or access was denied."
                .into(),
            action: "Unlock your Keychain, allow vidpipe access, then disconnect again".into(),
            kind: FailureKind::Other,
            details: error.details,
        }
    }
}

const LOGIN_ENDED: &str = "Facebook no longer accepts vidpipe's login. It lasts about 60 days, \
                           and ends sooner if you change your Facebook password or remove the app.";
const SLOW_DOWN: &str = "Facebook asked vidpipe to slow down";

/// Each Fetch failure category's title, likely cause and primary action.
fn fetch_message(kind: FetchErrorKind) -> (&'static str, &'static str, &'static str) {
    match kind {
        FetchErrorKind::ToolBroken => (
            "TikTok download failed",
            "TikTok may have changed its site.",
            "Update tools & retry",
        ),
        FetchErrorKind::Unavailable => (
            "This video isn't available",
            "The video may be private or deleted, or TikTok may be blocking it.",
            "Open the link in your browser to check it, then retry",
        ),
        FetchErrorKind::Offline => (
            "You're offline",
            "vidpipe couldn't reach TikTok. Your internet connection may be down.",
            "Check your internet connection. Waiting Jobs carry on by themselves when it's back",
        ),
        FetchErrorKind::UnsupportedLink => (
            "vidpipe can't download this link",
            "It doesn't lead to a single TikTok video. It may be a profile, a sound or a \
             photo post.",
            "Paste a link to a TikTok video instead",
        ),
        FetchErrorKind::Unknown => (
            "Couldn't fetch the video",
            "Something unexpected went wrong while downloading it.",
            "Retry. If it keeps happening, check Show details",
        ),
    }
}

/// Each publish failure category's title (where `{page}` is the Page's
/// name), likely cause and primary action.
fn publish_message(kind: PublishErrorKind) -> (&'static str, &'static str, &'static str) {
    match kind {
        PublishErrorKind::NotConnected => (
            "Facebook isn't connected",
            "vidpipe needs your Facebook account to publish to your Page.",
            "Connect Facebook. The Job publishes by itself once you're connected",
        ),
        PublishErrorKind::AccessRevoked => (
            "Facebook access has ended",
            LOGIN_ENDED,
            "Reconnect Facebook. The Job publishes by itself once you're connected",
        ),
        PublishErrorKind::PermissionMissing => (
            "vidpipe can't post to {page}",
            "A permission vidpipe needs was turned off, or your role on the Page changed.",
            "Reconnect Facebook and allow every permission vidpipe asks for",
        ),
        PublishErrorKind::VideoRejected => (
            "Facebook rejected the video",
            "Facebook didn't accept this video. Its format, length or size may not suit \
             Facebook, or it may break Facebook's rules.",
            "Check Show details for Facebook's reason. Retry if you think it was a mistake",
        ),
        PublishErrorKind::RateLimited => (
            SLOW_DOWN,
            "Too many requests reached Facebook in a short time.",
            "Nothing to do. vidpipe tries again by itself in 10 minutes",
        ),
        PublishErrorKind::Offline => (
            "Publishing waits for the internet",
            "vidpipe couldn't reach Facebook. Your internet connection may be down.",
            "Check your internet connection. Publishing carries on by itself when it's back",
        ),
        PublishErrorKind::ReelDailyLimit => (
            "The Page has reached its Reel limit",
            "Facebook allows 30 Reels a day from apps like vidpipe on each Page.",
            "Nothing to do. vidpipe posts it as a Page Video instead",
        ),
        PublishErrorKind::Unknown => (
            "Couldn't publish to {page}",
            "Something unexpected went wrong while publishing the video.",
            "Retry. If it keeps happening, check Show details",
        ),
    }
}
