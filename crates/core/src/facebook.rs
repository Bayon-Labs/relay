//! Connecting Facebook and choosing Pages (ADR-0001).

use url::Url;

use crate::{
    Event, FacebookApp, Failure, ListedPage, Notice, PageToken, Publisher, PublisherError,
    PublisherErrorKind, ReadModel, SecretKey, Secrets, Store, UserToken, VideoUploader,
};

/// Identifies a Facebook Page.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PageId(pub String);

/// The Facebook account vidpipe is connected to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FacebookAccount {
    pub id: String,
    pub name: String,
}

/// A Page the connected account has a role on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub id: PageId,
    pub name: String,
    pub availability: PageAvailability,
}

/// Whether vidpipe can publish to a [`Page`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageAvailability {
    Available,
    /// The Owner's role on the Page doesn't include creating content.
    NoContentRole,
    /// Facebook gave no Page token for the Page.
    NoPageToken,
}

impl PageAvailability {
    /// Why the Page can't be published to, in plain language.
    pub fn reason(self) -> Option<&'static str> {
        match self {
            PageAvailability::Available => None,
            PageAvailability::NoContentRole => Some(
                "Your role on this Page doesn't let you create content. \
                 Ask a Page admin to give you Facebook access with content permission.",
            ),
            PageAvailability::NoPageToken => Some(
                "Facebook didn't give vidpipe access to this Page. \
                 Connect Facebook again and select this Page when Facebook asks.",
            ),
        }
    }

    fn of(listed: &ListedPage) -> Self {
        if !listed.tasks.iter().any(|t| t == "CREATE_CONTENT") {
            PageAvailability::NoContentRole
        } else if listed.token.is_none() {
            PageAvailability::NoPageToken
        } else {
            PageAvailability::Available
        }
    }
}

/// What the Store keeps about Facebook. Nothing secret: tokens and the App
/// Secret live in [`Secrets`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FacebookRecord {
    pub account: Option<FacebookAccount>,
    pub pages: Vec<Page>,
    pub default_page: Option<PageId>,
}

/// Facebook in the read model.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FacebookModel {
    /// The developer app's App ID, once the Owner has saved the app. The App
    /// Secret is never in the read model.
    pub app_id: Option<String>,
    /// While a login is waiting for the browser: the login page it opened.
    pub login_url: Option<String>,
    /// The connected account, or `None` when disconnected.
    pub account: Option<FacebookAccount>,
    /// The account's Pages, in Facebook's order.
    pub pages: Vec<Page>,
    /// The Page a new Job targets unless the Owner changes it during Review.
    pub default_page: Option<PageId>,
}

impl FacebookModel {
    fn record(&self) -> FacebookRecord {
        FacebookRecord {
            account: self.account.clone(),
            pages: self.pages.clone(),
            default_page: self.default_page.clone(),
        }
    }
}

/// A login waiting for the browser to come back to the loopback redirect.
struct PendingLogin {
    redirect_uri: String,
    state: String,
}

/// The Facebook ports and the state of a login in progress.
pub(crate) struct Facebook {
    publisher: Box<dyn Publisher>,
    secrets: Box<dyn Secrets>,
    login: Option<PendingLogin>,
}

impl Facebook {
    /// Restores the saved connection: the account and Pages from the Store,
    /// and whether the developer app is saved from Secrets.
    pub(crate) fn attach(
        publisher: Box<dyn Publisher>,
        mut secrets: Box<dyn Secrets>,
        store: &mut dyn Store,
        model: &mut ReadModel,
    ) -> Self {
        match store.load_facebook() {
            Ok(record) => {
                model.facebook.account = record.account;
                model.facebook.pages = record.pages;
                model.facebook.default_page = record.default_page;
            }
            Err(error) => model.alerts.push(Failure::facebook_not_loaded(error)),
        }
        match secrets.read(&SecretKey::FacebookAppId) {
            Ok(app_id) => model.facebook.app_id = app_id,
            Err(error) => model.alerts.push(Failure::keychain_not_read(error)),
        }
        Self {
            publisher,
            secrets,
            login: None,
        }
    }

    pub(crate) fn save_app(
        &mut self,
        app_id: &str,
        app_secret: &str,
        model: &mut ReadModel,
    ) -> Result<Vec<Event>, Failure> {
        let app_id = app_id.trim();
        let app_secret = app_secret.trim();
        if app_id.is_empty() || !app_id.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Failure::app_id_invalid());
        }
        if app_secret.is_empty() {
            return Err(Failure::app_secret_missing());
        }
        let saved = self
            .secrets
            .write(&SecretKey::FacebookAppSecret, app_secret)
            .and_then(|()| self.secrets.write(&SecretKey::FacebookAppId, app_id));
        if let Err(error) = saved {
            // All or none: don't leave half an app behind.
            let _ = self.secrets.delete(&SecretKey::FacebookAppId);
            let _ = self.secrets.delete(&SecretKey::FacebookAppSecret);
            model.facebook.app_id = None;
            return Err(Failure::keychain_not_saved(error));
        }
        model.facebook.app_id = Some(app_id.to_owned());
        Ok(Vec::new())
    }

    pub(crate) fn connect(
        &mut self,
        redirect_uri: &str,
        model: &mut ReadModel,
    ) -> Result<Vec<Event>, Failure> {
        let app = self.app()?;
        let request = self.publisher.login_request(&app.app_id, redirect_uri);
        self.login = Some(PendingLogin {
            redirect_uri: redirect_uri.to_owned(),
            state: request.state,
        });
        model.facebook.login_url = Some(request.url.clone());
        Ok(vec![Event::OpenBrowser { url: request.url }])
    }

    pub(crate) fn cancel_login(&mut self, model: &mut ReadModel) -> Result<Vec<Event>, Failure> {
        self.login = None;
        model.facebook.login_url = None;
        Ok(Vec::new())
    }

    /// The browser came back to the loopback redirect at `redirect_url`.
    pub(crate) fn finish_login(
        &mut self,
        redirect_url: &str,
        store: &mut dyn Store,
        model: &mut ReadModel,
    ) -> Result<Vec<Event>, Failure> {
        let query: Vec<(String, String)> = Url::parse(redirect_url)
            .map(|url| url.query_pairs().into_owned().collect())
            .unwrap_or_default();
        let param = |name: &str| {
            query
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.as_str())
        };
        let Some(login) = &self.login else {
            return Err(Failure::login_not_finished(
                "The browser came back, but no Facebook login was in progress.",
                "redirect received with no login in progress".into(),
            ));
        };
        if param("state") != Some(login.state.as_str()) {
            return Err(Failure::login_not_finished(
                "The browser came back from a login vidpipe didn't start.",
                "redirect state doesn't match the login's state".into(),
            ));
        }
        let redirect_uri = login.redirect_uri.clone();
        self.login = None;
        model.facebook.login_url = None;

        if let Some(error) = param("error") {
            if error == "access_denied" {
                let notice = Notice::FacebookLoginCancelled;
                model.notices.push(notice.clone());
                return Ok(vec![Event::Notice(notice)]);
            }
            return Err(Failure::login_not_finished(
                "Facebook ended the login with an error.",
                format!(
                    "{error}: {}",
                    param("error_description").unwrap_or("no description")
                ),
            ));
        }
        let Some(code) = param("code") else {
            return Err(Failure::login_not_finished(
                "Facebook came back without a login code.",
                "redirect has neither code nor error".into(),
            ));
        };

        let app = self.app()?;
        let login_failure = |error: PublisherError| match error.kind {
            PublisherErrorKind::InvalidToken => Failure::login_not_finished(
                "Facebook refused the login code. It may have expired.",
                error.details,
            ),
            _ => Failure::from_publisher(error),
        };
        let short_lived = self
            .publisher
            .exchange_code(&app, &redirect_uri, code)
            .map_err(login_failure)?;
        let user_token = self
            .publisher
            .exchange_for_long_lived(&app, &short_lived)
            .map_err(login_failure)?;
        let account = self
            .publisher
            .account(&user_token)
            .map_err(Failure::from_publisher)?;
        let listed = self
            .publisher
            .pages(&user_token)
            .map_err(Failure::from_publisher)?;

        self.secrets
            .write(&SecretKey::FacebookUserToken, &user_token.0)
            .map_err(Failure::keychain_not_saved)?;
        let mut next = model.facebook.clone();
        next.account = Some(account);
        let notices = self.replace_pages(&mut next, listed)?;
        if let Err(error) = store.save_facebook(&next.record()) {
            let _ = self.secrets.delete(&SecretKey::FacebookUserToken);
            return Err(Failure::facebook_not_saved(error));
        }
        model.facebook = next;
        Ok(with_notices(vec![Event::FacebookConnected], notices, model))
    }

    pub(crate) fn refresh_pages(
        &mut self,
        store: &mut dyn Store,
        model: &mut ReadModel,
    ) -> Result<Vec<Event>, Failure> {
        let token = self
            .secrets
            .read(&SecretKey::FacebookUserToken)
            .map_err(Failure::keychain_not_read)?;
        let (Some(token), Some(_)) = (token, &model.facebook.account) else {
            return Err(Failure::facebook_not_connected());
        };
        let listed = self
            .publisher
            .pages(&UserToken(token))
            .map_err(Failure::from_publisher)?;
        let mut next = model.facebook.clone();
        let notices = self.replace_pages(&mut next, listed)?;
        store
            .save_facebook(&next.record())
            .map_err(Failure::facebook_not_saved)?;
        model.facebook = next;
        Ok(with_notices(vec![Event::PagesRefreshed], notices, model))
    }

    pub(crate) fn set_default_page(
        &mut self,
        page: PageId,
        store: &mut dyn Store,
        model: &mut ReadModel,
    ) -> Result<Vec<Event>, Failure> {
        let Some(listed) = model.facebook.pages.iter().find(|p| p.id == page) else {
            return Err(Failure::page_not_listed());
        };
        if let Some(reason) = listed.availability.reason() {
            return Err(Failure::page_unavailable(&listed.name, reason));
        }
        let mut next = model.facebook.clone();
        next.default_page = Some(page.clone());
        store
            .save_facebook(&next.record())
            .map_err(Failure::facebook_not_saved)?;
        model.facebook = next;
        Ok(vec![Event::DefaultPageSet(page)])
    }

    /// Forgets the account, its Pages and every token. The developer app stays.
    pub(crate) fn disconnect(
        &mut self,
        store: &mut dyn Store,
        model: &mut ReadModel,
    ) -> Result<Vec<Event>, Failure> {
        let mut keys = vec![SecretKey::FacebookUserToken];
        keys.extend(
            model
                .facebook
                .pages
                .iter()
                .map(|page| SecretKey::PageToken(page.id.clone())),
        );
        for key in &keys {
            self.secrets
                .delete(key)
                .map_err(Failure::keychain_not_deleted)?;
        }
        store
            .save_facebook(&FacebookRecord::default())
            .map_err(Failure::facebook_not_saved)?;
        self.login = None;
        model.facebook = FacebookModel {
            app_id: model.facebook.app_id.take(),
            ..FacebookModel::default()
        };
        Ok(vec![Event::FacebookDisconnected])
    }

    /// Puts the freshly listed Pages into `next`, saving their tokens and
    /// forgetting the tokens of Pages that are gone. A Default Page that can't
    /// be published to any more is cleared, with a notice.
    fn replace_pages(
        &mut self,
        next: &mut FacebookModel,
        listed: Vec<ListedPage>,
    ) -> Result<Vec<Notice>, Failure> {
        for page in &listed {
            if let Some(token) = &page.token {
                self.secrets
                    .write(&SecretKey::PageToken(page.id.clone()), &token.0)
                    .map_err(Failure::keychain_not_saved)?;
            }
        }
        for old in &next.pages {
            let still_has_token = listed
                .iter()
                .any(|page| page.id == old.id && page.token.is_some());
            if !still_has_token {
                let _ = self.secrets.delete(&SecretKey::PageToken(old.id.clone()));
            }
        }
        let old_pages = std::mem::take(&mut next.pages);
        next.pages = listed
            .into_iter()
            .map(|page| Page {
                availability: PageAvailability::of(&page),
                id: page.id,
                name: page.name,
            })
            .collect();

        let mut notices = Vec::new();
        if let Some(default) = &next.default_page {
            let still_available = next
                .pages
                .iter()
                .any(|p| &p.id == default && p.availability == PageAvailability::Available);
            if !still_available {
                let page_name = next
                    .pages
                    .iter()
                    .chain(&old_pages)
                    .find(|p| &p.id == default)
                    .map_or_else(|| default.0.clone(), |p| p.name.clone());
                notices.push(Notice::DefaultPageUnavailable { page_name });
                next.default_page = None;
            }
        }
        Ok(notices)
    }

    /// The Page token to publish to `page` with, or why it can't be
    /// published to.
    pub(crate) fn page_token(
        &mut self,
        page: &PageId,
        model: &ReadModel,
    ) -> Result<PageToken, Failure> {
        let listed = publishable_page(page, model)?;
        let token = self
            .secrets
            .read(&SecretKey::PageToken(page.clone()))
            .map_err(Failure::keychain_not_read)?;
        let reason = PageAvailability::NoPageToken.reason().unwrap_or_default();
        token
            .map(PageToken)
            .ok_or_else(|| Failure::page_unavailable(&listed.name, reason))
    }

    /// Who uploads a Page Video's file: the saved developer app and the
    /// Owner's user token.
    pub(crate) fn video_uploader(&mut self) -> Result<VideoUploader, Failure> {
        let app = self.app()?;
        let token = self
            .secrets
            .read(&SecretKey::FacebookUserToken)
            .map_err(Failure::keychain_not_read)?
            .ok_or_else(Failure::facebook_not_connected)?;
        Ok(VideoUploader {
            app_id: app.app_id,
            user_token: UserToken(token),
        })
    }

    /// The saved developer app, or why it can't be used.
    fn app(&mut self) -> Result<FacebookApp, Failure> {
        let id = self
            .secrets
            .read(&SecretKey::FacebookAppId)
            .map_err(Failure::keychain_not_read)?;
        let secret = self
            .secrets
            .read(&SecretKey::FacebookAppSecret)
            .map_err(Failure::keychain_not_read)?;
        match (id, secret) {
            (Some(app_id), Some(app_secret)) => Ok(FacebookApp { app_id, app_secret }),
            _ => Err(Failure::app_not_set_up()),
        }
    }
}

/// The listed Page `page`, if the Owner can publish to it.
pub(crate) fn publishable_page<'a>(
    page: &PageId,
    model: &'a ReadModel,
) -> Result<&'a Page, Failure> {
    if model.facebook.account.is_none() {
        return Err(Failure::facebook_not_connected());
    }
    let Some(listed) = model.facebook.pages.iter().find(|p| p.id == *page) else {
        return Err(Failure::page_not_listed());
    };
    if let Some(reason) = listed.availability.reason() {
        return Err(Failure::page_unavailable(&listed.name, reason));
    }
    Ok(listed)
}

fn with_notices(mut events: Vec<Event>, notices: Vec<Notice>, model: &mut ReadModel) -> Vec<Event> {
    for notice in notices {
        model.notices.push(notice.clone());
        events.push(Event::Notice(notice));
    }
    events
}
