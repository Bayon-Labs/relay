//! The whole connect flow: the pipeline core with the real Graph adapter and
//! loopback redirect, against the local fake Graph API. The browser is
//! simulated by following the login URL's `state` back to the redirect.

mod fake_graph;

use std::io::{Read as _, Write as _};
use std::net::TcpStream;
use std::thread;
use std::time::Duration;

use fake_graph::{FakeGraph, ok};
use vidpipe_core::fakes::{InMemorySecrets, InMemoryStore};
use vidpipe_core::{Command, Event, PageAvailability, PageId, Pipeline, SecretKey};
use vidpipe_publisher_facebook::{GraphPublisher, LoopbackRedirect};

#[test]
fn connecting_through_the_browser_ends_with_the_pages_listed_and_tokens_in_secrets() {
    let graph = FakeGraph::start(|request| match request.path.as_str() {
        "/v27.0/oauth/access_token" if request.query.contains_key("code") => {
            ok(r#"{"access_token":"EAAshort","token_type":"bearer","expires_in":3600}"#)
        }
        "/v27.0/oauth/access_token" => {
            ok(r#"{"access_token":"EAAlong","token_type":"bearer","expires_in":5183944}"#)
        }
        "/v27.0/me" => ok(r#"{"id":"10001","name":"Sokha Owner"}"#),
        "/v27.0/me/accounts" => ok(r#"{"data":[{"access_token":"EAApage201",
            "name":"Khmer Drama Daily","id":"201",
            "tasks":["ANALYZE","ADVERTISE","MODERATE","CREATE_CONTENT","MANAGE"]}],
            "paging":{"cursors":{"before":"a","after":"b"}}}"#),
        _ => (404, "{}".into()),
    });
    let secrets = InMemorySecrets::default();
    let mut pipeline = Pipeline::open(InMemoryStore::default())
        .unwrap()
        .with_facebook(
            GraphPublisher::with_graph_url(&graph.base_url),
            secrets.clone(),
        );
    pipeline.execute(Command::SaveFacebookApp {
        app_id: "1234567890".into(),
        app_secret: "the-app-secret".into(),
    });

    let redirect = LoopbackRedirect::bind(0).unwrap();
    let port = redirect.port();
    let events = pipeline.execute(Command::ConnectFacebook {
        redirect_uri: redirect.redirect_uri(),
    });
    let [Event::OpenBrowser { url }] = events.as_slice() else {
        panic!("expected the browser to open, got {events:?}");
    };
    let state = url::Url::parse(url)
        .unwrap()
        .query_pairs()
        .find(|(k, _)| k == "state")
        .unwrap()
        .1
        .into_owned();
    let waiting = thread::spawn(move || redirect.wait(Duration::from_secs(10)));
    // Facebook sends the browser back with a code and the state.
    let mut browser = TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(
        browser,
        "GET /facebook/callback?code=AQDcode&state={state} HTTP/1.1\r\nHost: localhost\r\n\r\n"
    )
    .unwrap();
    browser.read_to_string(&mut String::new()).unwrap();
    let redirect_url = waiting.join().unwrap().unwrap();

    let events = pipeline.execute(Command::FinishFacebookLogin { redirect_url });

    assert_eq!(events, vec![Event::FacebookConnected]);
    let facebook = &pipeline.read_model().facebook;
    assert_eq!(facebook.account.as_ref().unwrap().name, "Sokha Owner");
    assert_eq!(facebook.pages.len(), 1);
    assert_eq!(facebook.pages[0].availability, PageAvailability::Available);
    assert_eq!(
        secrets.value(&SecretKey::FacebookUserToken).as_deref(),
        Some("EAAlong")
    );
    assert_eq!(
        secrets
            .value(&SecretKey::PageToken(PageId("201".into())))
            .as_deref(),
        Some("EAApage201")
    );
    let code_exchange = &graph.requests()[0];
    assert_eq!(
        code_exchange.query["redirect_uri"],
        format!("http://localhost:{port}/facebook/callback")
    );
}
