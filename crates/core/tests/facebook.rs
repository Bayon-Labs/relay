//! Connecting Facebook and choosing Pages, driven through the pipeline core's
//! public API against fake Store, Secrets and Publisher ports.

use vidpipe_core::fakes::{FakePublisher, InMemorySecrets, InMemoryStore, PublisherStep};
use vidpipe_core::{
    Command, Event, FacebookAccount, Failure, Notice, PageAvailability, PageId, Pipeline,
    PublisherError, PublisherErrorKind, SecretKey,
};

struct World {
    store: InMemoryStore,
    secrets: InMemorySecrets,
    publisher: FakePublisher,
}

impl World {
    fn new() -> Self {
        Self {
            store: InMemoryStore::default(),
            secrets: InMemorySecrets::default(),
            publisher: FakePublisher::default(),
        }
    }

    /// Opens a Pipeline on clones of the shared fakes, like relaunching the app.
    fn open(&self) -> Pipeline<InMemoryStore> {
        Pipeline::open(self.store.clone())
            .unwrap()
            .with_facebook(self.publisher.clone(), self.secrets.clone())
    }
}

#[test]
fn saving_the_developer_app_keeps_id_and_secret_in_the_keychain_only() {
    let world = World::new();
    let mut pipeline = world.open();

    pipeline.execute(Command::SaveFacebookApp {
        app_id: " 1234567890 ".into(),
        app_secret: "s3cr3t-app-secret".into(),
    });

    assert_eq!(
        world.secrets.value(&SecretKey::FacebookAppId).as_deref(),
        Some("1234567890")
    );
    assert_eq!(
        world
            .secrets
            .value(&SecretKey::FacebookAppSecret)
            .as_deref(),
        Some("s3cr3t-app-secret")
    );
    assert_eq!(
        pipeline.read_model().facebook.app_id.as_deref(),
        Some("1234567890")
    );
    assert!(!format!("{:?}", world.store).contains("s3cr3t"));
    assert!(!format!("{:?}", pipeline.read_model()).contains("s3cr3t"));
    // After a relaunch the app still counts as set up.
    assert_eq!(
        world.open().read_model().facebook.app_id.as_deref(),
        Some("1234567890")
    );
}

const REDIRECT_URI: &str = "http://localhost:47863/facebook/callback";

fn save_app(pipeline: &mut Pipeline<InMemoryStore>) {
    pipeline.execute(Command::SaveFacebookApp {
        app_id: "1234567890".into(),
        app_secret: "app-secret".into(),
    });
}

fn connect(pipeline: &mut Pipeline<InMemoryStore>) -> Vec<Event> {
    pipeline.execute(Command::ConnectFacebook {
        redirect_uri: REDIRECT_URI.into(),
    })
}

fn only_failure(events: &[Event]) -> &Failure {
    let [Event::Failed(failure)] = events else {
        panic!("expected one failure, got {events:?}");
    };
    failure
}

#[test]
fn an_app_id_that_is_not_a_number_or_a_missing_secret_is_refused() {
    let world = World::new();
    let mut pipeline = world.open();

    let events = pipeline.execute(Command::SaveFacebookApp {
        app_id: "my app".into(),
        app_secret: "app-secret".into(),
    });
    assert_eq!(
        only_failure(&events).title,
        "That App ID doesn't look right"
    );

    let events = pipeline.execute(Command::SaveFacebookApp {
        app_id: "1234567890".into(),
        app_secret: "  ".into(),
    });
    assert_eq!(only_failure(&events).title, "The App Secret is missing");

    assert!(world.secrets.keys().is_empty());
    assert_eq!(pipeline.read_model().facebook.app_id, None);
}

#[test]
fn when_the_keychain_cannot_be_written_the_owner_is_told_and_nothing_is_saved() {
    let world = World::new();
    world
        .secrets
        .fail_with("errSecInteractionNotAllowed (-25308)");
    let mut pipeline = world.open();

    let events = pipeline.execute(Command::SaveFacebookApp {
        app_id: "1234567890".into(),
        app_secret: "app-secret".into(),
    });

    let failure = only_failure(&events);
    assert_eq!(failure.title, "Couldn't save to the Keychain");
    assert_eq!(failure.details, "errSecInteractionNotAllowed (-25308)");
    assert_eq!(pipeline.read_model().facebook.app_id, None);
    assert_eq!(pipeline.read_model().alerts.last(), Some(failure));
}

#[test]
fn connecting_before_the_app_is_saved_asks_for_the_app_first() {
    let world = World::new();
    let mut pipeline = world.open();

    let events = connect(&mut pipeline);

    assert_eq!(
        only_failure(&events).title,
        "Add your Facebook app before connecting"
    );
    assert_eq!(pipeline.read_model().facebook.login_url, None);
}

#[test]
fn connecting_opens_the_facebook_login_in_the_browser() {
    let world = World::new();
    let mut pipeline = world.open();
    save_app(&mut pipeline);

    let events = connect(&mut pipeline);

    let [Event::OpenBrowser { url }] = events.as_slice() else {
        panic!("expected the browser to open, got {events:?}");
    };
    assert!(url.contains("client_id=1234567890"), "{url}");
    assert!(url.contains(REDIRECT_URI), "{url}");
    assert_eq!(
        pipeline.read_model().facebook.login_url.as_deref(),
        Some(url.as_str())
    );
}

/// The browser coming back to the loopback redirect.
fn come_back(pipeline: &mut Pipeline<InMemoryStore>, query: &str) -> Vec<Event> {
    pipeline.execute(Command::FinishFacebookLogin {
        redirect_url: format!("{REDIRECT_URI}?{query}"),
    })
}

/// Saves the app, connects and logs in as the Fake's account.
fn connected(world: &World) -> Pipeline<InMemoryStore> {
    let mut pipeline = world.open();
    save_app(&mut pipeline);
    connect(&mut pipeline);
    come_back(&mut pipeline, "code=abc123&state=state-1#_=_");
    pipeline
}

fn page_names(pipeline: &Pipeline<InMemoryStore>) -> Vec<String> {
    let facebook = &pipeline.read_model().facebook;
    facebook.pages.iter().map(|p| p.name.clone()).collect()
}

#[test]
fn logging_in_connects_the_account_and_lists_its_pages() {
    let world = World::new();
    world.publisher.set_account("10001", "Sokha Owner");
    world.publisher.set_pages(vec![
        FakePublisher::page("201", "Khmer Drama Daily"),
        FakePublisher::page("202", "Funny Clips KH"),
    ]);
    let mut pipeline = world.open();
    save_app(&mut pipeline);
    connect(&mut pipeline);

    let events = come_back(&mut pipeline, "code=abc123&state=state-1#_=_");

    assert_eq!(events, vec![Event::FacebookConnected]);
    let facebook = &pipeline.read_model().facebook;
    assert_eq!(
        facebook.account,
        Some(FacebookAccount {
            id: "10001".into(),
            name: "Sokha Owner".into()
        })
    );
    assert_eq!(facebook.login_url, None);
    assert_eq!(
        page_names(&pipeline),
        ["Khmer Drama Daily", "Funny Clips KH"]
    );
    assert!(
        facebook
            .pages
            .iter()
            .all(|p| p.availability == PageAvailability::Available)
    );
}

#[test]
fn the_long_lived_user_token_and_page_tokens_go_to_the_keychain_only() {
    let world = World::new();
    world
        .publisher
        .set_pages(vec![FakePublisher::page("201", "Khmer Drama Daily")]);

    let pipeline = connected(&world);

    assert_eq!(
        world
            .secrets
            .value(&SecretKey::FacebookUserToken)
            .as_deref(),
        Some("long-lived-abc123")
    );
    assert_eq!(
        world
            .secrets
            .value(&SecretKey::PageToken(PageId("201".into())))
            .as_deref(),
        Some("page-token-201")
    );
    for secret in ["long-lived", "short-lived", "page-token", "app-secret"] {
        assert!(!format!("{:?}", world.store).contains(secret), "{secret}");
        assert!(
            !format!("{:?}", pipeline.read_model()).contains(secret),
            "{secret}"
        );
    }
}

#[test]
fn the_connection_and_pages_are_restored_after_a_relaunch() {
    let world = World::new();
    world.publisher.set_account("10001", "Sokha Owner");
    world
        .publisher
        .set_pages(vec![FakePublisher::page("201", "Khmer Drama Daily")]);
    let before = connected(&world);
    let saved = before.read_model().facebook.clone();
    drop(before);

    let after = world.open();

    assert_eq!(after.read_model().facebook, saved);
}

#[test]
fn pages_without_a_content_creation_role_are_listed_as_unavailable_with_the_reason() {
    let world = World::new();
    let mut analyst = FakePublisher::page("203", "Cousin's Shop");
    analyst.tasks = vec!["ANALYZE".into()];
    let mut tokenless = FakePublisher::page("204", "Old Page");
    tokenless.token = None;
    world.publisher.set_pages(vec![
        FakePublisher::page("201", "Khmer Drama Daily"),
        analyst,
        tokenless,
    ]);

    let pipeline = connected(&world);

    let pages = &pipeline.read_model().facebook.pages;
    assert_eq!(pages[0].availability, PageAvailability::Available);
    assert_eq!(pages[1].availability, PageAvailability::NoContentRole);
    assert_eq!(pages[2].availability, PageAvailability::NoPageToken);
    assert_eq!(PageAvailability::Available.reason(), None);
    assert_eq!(
        PageAvailability::NoContentRole.reason(),
        Some(
            "Your role on this Page doesn't let you create content. \
             Ask a Page admin to give you Facebook access with content permission."
        )
    );
    assert!(PageAvailability::NoPageToken.reason().is_some());
    assert_eq!(
        world.secrets.keys(),
        vec![
            SecretKey::FacebookAppId,
            SecretKey::FacebookAppSecret,
            SecretKey::FacebookUserToken,
            SecretKey::PageToken(PageId("201".into())),
            SecretKey::PageToken(PageId("203".into())),
        ]
    );
}

#[test]
fn a_redirect_with_the_wrong_state_is_refused_and_nothing_is_saved() {
    let world = World::new();
    let mut pipeline = world.open();
    save_app(&mut pipeline);
    connect(&mut pipeline);

    let events = come_back(&mut pipeline, "code=abc123&state=forged");

    assert_eq!(only_failure(&events).title, "Facebook login didn't finish");
    assert_eq!(pipeline.read_model().facebook.account, None);
    assert_eq!(world.secrets.value(&SecretKey::FacebookUserToken), None);
    // The login is still waiting for the real redirect.
    assert!(pipeline.read_model().facebook.login_url.is_some());
    assert_eq!(
        come_back(&mut pipeline, "code=abc123&state=state-1"),
        vec![Event::FacebookConnected]
    );
}

#[test]
fn a_redirect_when_no_login_was_started_is_refused() {
    let world = World::new();
    let mut pipeline = world.open();
    save_app(&mut pipeline);

    let events = come_back(&mut pipeline, "code=abc123&state=state-1");

    assert_eq!(only_failure(&events).title, "Facebook login didn't finish");
    assert_eq!(pipeline.read_model().facebook.account, None);
}

#[test]
fn cancelling_on_facebook_ends_the_login_with_a_notice() {
    let world = World::new();
    let mut pipeline = world.open();
    save_app(&mut pipeline);
    connect(&mut pipeline);

    let events = come_back(
        &mut pipeline,
        "error_reason=user_denied&error=access_denied&error_description=Permissions+error.&state=state-1",
    );

    assert_eq!(events, vec![Event::Notice(Notice::FacebookLoginCancelled)]);
    assert_eq!(
        Notice::FacebookLoginCancelled.message(),
        "Facebook login was cancelled."
    );
    assert_eq!(pipeline.read_model().facebook.login_url, None);
    assert_eq!(pipeline.read_model().facebook.account, None);
}

#[test]
fn giving_up_on_the_browser_ends_the_login() {
    let world = World::new();
    let mut pipeline = world.open();
    save_app(&mut pipeline);
    connect(&mut pipeline);

    pipeline.execute(Command::CancelFacebookLogin);

    assert_eq!(pipeline.read_model().facebook.login_url, None);
    let events = come_back(&mut pipeline, "code=abc123&state=state-1");
    assert_eq!(only_failure(&events).title, "Facebook login didn't finish");
}

fn page_id(id: &str) -> PageId {
    PageId(id.into())
}

#[test]
fn refreshing_lists_the_pages_again_and_forgets_tokens_of_pages_that_are_gone() {
    let world = World::new();
    world.publisher.set_pages(vec![
        FakePublisher::page("201", "Khmer Drama Daily"),
        FakePublisher::page("202", "Funny Clips KH"),
    ]);
    let mut pipeline = connected(&world);
    world.publisher.set_pages(vec![
        FakePublisher::page("202", "Funny Clips KH"),
        FakePublisher::page("205", "New Page"),
    ]);

    let events = pipeline.execute(Command::RefreshPages);

    assert_eq!(events, vec![Event::PagesRefreshed]);
    assert_eq!(page_names(&pipeline), ["Funny Clips KH", "New Page"]);
    assert_eq!(
        world.secrets.value(&SecretKey::PageToken(page_id("201"))),
        None
    );
    assert_eq!(
        world
            .secrets
            .value(&SecretKey::PageToken(page_id("205")))
            .as_deref(),
        Some("page-token-205")
    );
    assert_eq!(world.open().read_model().facebook.pages.len(), 2);
}

#[test]
fn refreshing_when_not_connected_asks_to_connect_first() {
    let world = World::new();
    let mut pipeline = world.open();
    save_app(&mut pipeline);

    let events = pipeline.execute(Command::RefreshPages);

    assert_eq!(only_failure(&events).title, "Facebook isn't connected");
}

#[test]
fn when_the_user_token_has_expired_refreshing_asks_to_connect_again_and_keeps_the_pages() {
    let world = World::new();
    world
        .publisher
        .set_pages(vec![FakePublisher::page("201", "Khmer Drama Daily")]);
    let mut pipeline = connected(&world);
    world.publisher.fail_next(
        PublisherStep::Pages,
        PublisherError::new(
            PublisherErrorKind::InvalidToken,
            "Error validating access token: Session has expired",
        ),
    );

    let events = pipeline.execute(Command::RefreshPages);

    let failure = only_failure(&events);
    assert_eq!(failure.title, "Your Facebook connection has expired");
    assert_eq!(failure.action, "Click Connect Facebook to log in again");
    assert_eq!(
        failure.details,
        "Error validating access token: Session has expired"
    );
    assert_eq!(page_names(&pipeline), ["Khmer Drama Daily"]);
}

#[test]
fn facebook_failures_during_login_are_explained_in_plain_language() {
    let cases = [
        (
            PublisherStep::ExchangeCode,
            PublisherErrorKind::InvalidApp,
            "Facebook didn't accept your app",
        ),
        (
            PublisherStep::ExchangeCode,
            PublisherErrorKind::InvalidToken,
            "Facebook login didn't finish",
        ),
        (
            PublisherStep::ExchangeForLongLived,
            PublisherErrorKind::Network,
            "Couldn't reach Facebook",
        ),
        (
            PublisherStep::Pages,
            PublisherErrorKind::PermissionMissing,
            "vidpipe is missing a Facebook permission",
        ),
        (
            PublisherStep::Account,
            PublisherErrorKind::RateLimited,
            "Facebook asked vidpipe to slow down",
        ),
        (
            PublisherStep::Pages,
            PublisherErrorKind::Other,
            "Facebook reported a problem",
        ),
    ];
    for (step, kind, title) in cases {
        let world = World::new();
        world
            .publisher
            .fail_next(step, PublisherError::new(kind, "raw graph error"));
        let mut pipeline = world.open();
        save_app(&mut pipeline);
        connect(&mut pipeline);

        let events = come_back(&mut pipeline, "code=abc123&state=state-1");

        let failure = only_failure(&events);
        assert_eq!(failure.title, title, "{step:?} {kind:?}");
        assert!(!failure.cause.is_empty() && !failure.action.is_empty());
        assert_eq!(failure.details, "raw graph error");
        assert_eq!(pipeline.read_model().facebook.account, None);
        assert_eq!(pipeline.read_model().facebook.login_url, None);
        assert_eq!(world.secrets.value(&SecretKey::FacebookUserToken), None);
    }
}

#[test]
fn the_default_page_is_saved() {
    let world = World::new();
    world.publisher.set_pages(vec![
        FakePublisher::page("201", "Khmer Drama Daily"),
        FakePublisher::page("202", "Funny Clips KH"),
    ]);
    let mut pipeline = connected(&world);

    let events = pipeline.execute(Command::SetDefaultPage {
        page: page_id("202"),
    });

    assert_eq!(events, vec![Event::DefaultPageSet(page_id("202"))]);
    assert_eq!(
        pipeline.read_model().facebook.default_page,
        Some(page_id("202"))
    );
    assert_eq!(
        world.open().read_model().facebook.default_page,
        Some(page_id("202"))
    );
}

#[test]
fn an_unavailable_or_unknown_page_cannot_be_the_default_page() {
    let world = World::new();
    let mut analyst = FakePublisher::page("203", "Cousin's Shop");
    analyst.tasks = vec!["ANALYZE".into()];
    world.publisher.set_pages(vec![analyst]);
    let mut pipeline = connected(&world);

    let events = pipeline.execute(Command::SetDefaultPage {
        page: page_id("203"),
    });
    let failure = only_failure(&events);
    assert_eq!(failure.title, "Can't publish to Cousin's Shop");
    assert_eq!(
        Some(failure.cause.as_str()),
        PageAvailability::NoContentRole.reason()
    );

    let events = pipeline.execute(Command::SetDefaultPage {
        page: page_id("999"),
    });
    assert_eq!(only_failure(&events).title, "That Page isn't listed");
    assert_eq!(pipeline.read_model().facebook.default_page, None);
}

#[test]
fn when_the_default_page_is_no_longer_available_after_a_refresh_it_is_cleared_with_a_notice() {
    let world = World::new();
    world
        .publisher
        .set_pages(vec![FakePublisher::page("201", "Khmer Drama Daily")]);
    let mut pipeline = connected(&world);
    pipeline.execute(Command::SetDefaultPage {
        page: page_id("201"),
    });
    world.publisher.set_pages(vec![]);

    let events = pipeline.execute(Command::RefreshPages);

    let notice = Notice::DefaultPageUnavailable {
        page_name: "Khmer Drama Daily".into(),
    };
    assert_eq!(
        notice.message(),
        "Khmer Drama Daily can't be published to any more, so it's no longer the Default Page."
    );
    assert_eq!(events, vec![Event::PagesRefreshed, Event::Notice(notice)]);
    assert_eq!(pipeline.read_model().facebook.default_page, None);
    assert_eq!(world.open().read_model().facebook.default_page, None);
}

#[test]
fn disconnecting_removes_the_tokens_and_the_pages_but_keeps_the_app() {
    let world = World::new();
    world.publisher.set_pages(vec![
        FakePublisher::page("201", "Khmer Drama Daily"),
        FakePublisher::page("202", "Funny Clips KH"),
    ]);
    let mut pipeline = connected(&world);
    pipeline.execute(Command::SetDefaultPage {
        page: page_id("201"),
    });

    let events = pipeline.execute(Command::DisconnectFacebook);

    assert_eq!(events, vec![Event::FacebookDisconnected]);
    assert_eq!(
        world.secrets.keys(),
        vec![SecretKey::FacebookAppId, SecretKey::FacebookAppSecret]
    );
    let facebook = &pipeline.read_model().facebook;
    assert_eq!(facebook.account, None);
    assert!(facebook.pages.is_empty());
    assert_eq!(facebook.default_page, None);
    assert_eq!(facebook.app_id.as_deref(), Some("1234567890"));
    assert_eq!(world.open().read_model().facebook, facebook.clone());
}

#[test]
fn when_the_keychain_cannot_be_read_at_launch_the_owner_is_told() {
    let world = World::new();
    world.secrets.fail_with("errSecAuthFailed (-25293)");

    let pipeline = world.open();

    let [failure] = pipeline.read_model().alerts.as_slice() else {
        panic!("expected one alert");
    };
    assert_eq!(failure.title, "Couldn't read from the Keychain");
    assert_eq!(failure.details, "errSecAuthFailed (-25293)");
}
