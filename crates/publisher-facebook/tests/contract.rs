//! Contract tests for the Graph API Publisher, against a local fake Graph API.
//! Requests and response bodies follow Meta's docs for v27.0: "Manually Build
//! a Login Flow", "Long-lived access tokens", "User Accounts" and "Handle
//! Errors".

mod fake_graph;

use fake_graph::{FakeGraph, graph_error, ok};
use vidpipe_core::{
    FacebookAccount, FacebookApp, PageId, PageToken, Publisher, PublisherErrorKind, UserToken,
};
use vidpipe_publisher_facebook::GraphPublisher;

const REDIRECT_URI: &str = "http://localhost:47863/facebook/callback";

fn app() -> FacebookApp {
    FacebookApp {
        app_id: "1234567890".into(),
        app_secret: "the-app-secret".into(),
    }
}

fn publisher(graph: &FakeGraph) -> GraphPublisher {
    GraphPublisher::with_graph_url(&graph.base_url)
}

#[test]
fn the_login_request_opens_the_v27_oauth_dialog_asking_for_the_page_permissions() {
    let mut publisher = GraphPublisher::new();

    let first = publisher.login_request("1234567890", REDIRECT_URI);
    let second = publisher.login_request("1234567890", REDIRECT_URI);

    let url = url::Url::parse(&first.url).unwrap();
    assert_eq!(url.host_str(), Some("www.facebook.com"));
    assert_eq!(url.path(), "/v27.0/dialog/oauth");
    let query: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
    assert_eq!(query["client_id"], "1234567890");
    assert_eq!(query["redirect_uri"], REDIRECT_URI);
    assert_eq!(query["response_type"], "code");
    assert_eq!(
        query["scope"],
        "pages_show_list,pages_read_engagement,pages_manage_posts"
    );
    assert_eq!(query["state"], first.state);
    assert!(
        first.state.len() >= 32,
        "state is unguessable: {}",
        first.state
    );
    assert_ne!(first.state, second.state);
}

#[test]
fn the_code_is_exchanged_with_the_same_redirect_uri_and_the_app_secret() {
    let graph = FakeGraph::start(|_| {
        ok(r#"{"access_token":"EAAshort","token_type":"bearer","expires_in":5183944}"#)
    });

    let token = publisher(&graph)
        .exchange_code(&app(), REDIRECT_URI, "AQDcode")
        .unwrap();

    assert_eq!(token, UserToken("EAAshort".into()));
    let request = graph.only_request();
    assert_eq!(request.method, "GET");
    assert_eq!(request.path, "/v27.0/oauth/access_token");
    assert_eq!(request.query["client_id"], "1234567890");
    assert_eq!(request.query["redirect_uri"], REDIRECT_URI);
    assert_eq!(request.query["client_secret"], "the-app-secret");
    assert_eq!(request.query["code"], "AQDcode");
}

#[test]
fn the_short_lived_token_is_exchanged_for_a_long_lived_one() {
    let graph = FakeGraph::start(|_| {
        ok(r#"{"access_token":"EAAlong","token_type":"bearer","expires_in":5183944}"#)
    });

    let token = publisher(&graph)
        .exchange_for_long_lived(&app(), &UserToken("EAAshort".into()))
        .unwrap();

    assert_eq!(token, UserToken("EAAlong".into()));
    let request = graph.only_request();
    assert_eq!(request.path, "/v27.0/oauth/access_token");
    assert_eq!(request.query["grant_type"], "fb_exchange_token");
    assert_eq!(request.query["client_id"], "1234567890");
    assert_eq!(request.query["client_secret"], "the-app-secret");
    assert_eq!(request.query["fb_exchange_token"], "EAAshort");
}

#[test]
fn the_account_is_read_from_me() {
    let graph = FakeGraph::start(|_| ok(r#"{"id":"10001","name":"Sokha Owner"}"#));

    let account = publisher(&graph)
        .account(&UserToken("EAAlong".into()))
        .unwrap();

    assert_eq!(
        account,
        FacebookAccount {
            id: "10001".into(),
            name: "Sokha Owner".into()
        }
    );
    let request = graph.only_request();
    assert_eq!(request.path, "/v27.0/me");
    assert_eq!(request.query["fields"], "id,name");
    assert_eq!(request.query["access_token"], "EAAlong");
}

#[test]
fn pages_are_listed_with_tasks_and_page_tokens_across_every_page_of_results() {
    let graph = FakeGraph::start(|request| match request.query.get("after") {
        None => ok(&format!(
            r#"{{"data":[
                {{"access_token":"EAApage201","category":"Brand",
                  "category_list":[{{"id":"1605186416478696","name":"Brand"}}],
                  "name":"Khmer Drama Daily","id":"201",
                  "tasks":["ANALYZE","ADVERTISE","MODERATE","CREATE_CONTENT","MANAGE"]}}
              ],
              "paging":{{"cursors":{{"before":"QVFIUa","after":"QVFIUb"}},
                         "next":"{}/me/accounts?access_token=EAAlong&fields=id%2Cname%2Ctasks%2Caccess_token&limit=100&after=QVFIUb"}}}}"#,
            request.base_url
        )),
        Some(_) => ok(r#"{"data":[
                {"name":"Cousin's Shop","id":"203","tasks":["ANALYZE"],"access_token":"EAApage203"},
                {"name":"Old Page","id":"204","tasks":["CREATE_CONTENT"]}
              ],
              "paging":{"cursors":{"before":"QVFIUc","after":"QVFIUd"}}}"#),
    });

    let pages = publisher(&graph)
        .pages(&UserToken("EAAlong".into()))
        .unwrap();

    let summary: Vec<_> = pages
        .iter()
        .map(|p| {
            (
                p.id.clone(),
                p.name.as_str(),
                p.tasks.len(),
                p.token.clone(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        vec![
            (
                PageId("201".into()),
                "Khmer Drama Daily",
                5,
                Some(PageToken("EAApage201".into()))
            ),
            (
                PageId("203".into()),
                "Cousin's Shop",
                1,
                Some(PageToken("EAApage203".into()))
            ),
            (PageId("204".into()), "Old Page", 1, None),
        ]
    );
    assert!(pages[0].tasks.contains(&"CREATE_CONTENT".to_owned()));
    let requests = graph.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].path, "/v27.0/me/accounts");
    assert_eq!(requests[0].query["access_token"], "EAAlong");
    assert_eq!(requests[0].query["fields"], "id,name,tasks,access_token");
    assert_eq!(requests[1].query["after"], "QVFIUb");
}

#[test]
fn graph_errors_are_classified_and_keep_the_raw_message_without_secrets() {
    let cases = [
        (
            graph_error(400, 1, "OAuthException", "Error validating client secret."),
            PublisherErrorKind::InvalidApp,
        ),
        (
            graph_error(
                400,
                101,
                "OAuthException",
                "Error validating application. Invalid application ID.",
            ),
            PublisherErrorKind::InvalidApp,
        ),
        (
            graph_error(
                400,
                100,
                "OAuthException",
                "This authorization code has been used.",
            ),
            PublisherErrorKind::InvalidToken,
        ),
        (
            graph_error(
                500,
                2,
                "OAuthException",
                "An unexpected error has occurred.",
            ),
            PublisherErrorKind::Other,
        ),
        (
            graph_error(
                400,
                4,
                "OAuthException",
                "Application request limit reached",
            ),
            PublisherErrorKind::RateLimited,
        ),
    ];
    for ((status, body), kind) in cases {
        let graph = FakeGraph::start(move |_| (status, body.clone()));

        let error = publisher(&graph)
            .exchange_code(&app(), REDIRECT_URI, "AQDcode")
            .unwrap_err();

        assert_eq!(error.kind, kind, "{}", error.details);
        assert!(error.details.contains("EJplcsCHuLu"), "{}", error.details);
        assert!(
            !error.details.contains("the-app-secret"),
            "{}",
            error.details
        );
        assert!(!error.details.contains("AQDcode"), "{}", error.details);
    }
}

#[test]
fn an_expired_user_token_or_a_missing_permission_is_classified() {
    let graph = FakeGraph::start(|request| match request.path.as_str() {
        "/v27.0/me" => graph_error(
            400,
            190,
            "OAuthException",
            "Error validating access token: Session has expired on Sunday, 20-Dec-26.",
        ),
        _ => graph_error(
            403,
            200,
            "OAuthException",
            "(#200) Requires pages_show_list permission",
        ),
    });
    let mut publisher = publisher(&graph);

    let expired = publisher.account(&UserToken("EAAlong".into())).unwrap_err();
    let denied = publisher.pages(&UserToken("EAAlong".into())).unwrap_err();

    assert_eq!(expired.kind, PublisherErrorKind::InvalidToken);
    assert!(expired.details.contains("Session has expired"));
    assert!(!expired.details.contains("EAAlong"));
    assert_eq!(denied.kind, PublisherErrorKind::PermissionMissing);
}

#[test]
fn an_unreachable_graph_api_is_a_network_error_without_secrets() {
    // Nothing listens on this port.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base_url = format!("http://{}/v27.0", listener.local_addr().unwrap());
    drop(listener);

    let error = GraphPublisher::with_graph_url(&base_url)
        .exchange_code(&app(), REDIRECT_URI, "AQDcode")
        .unwrap_err();

    assert_eq!(error.kind, PublisherErrorKind::Network);
    assert!(
        !error.details.contains("the-app-secret"),
        "{}",
        error.details
    );
}

#[test]
fn a_response_that_is_not_graph_json_is_reported_with_its_status() {
    let graph = FakeGraph::start(|_| (502, "<html>Bad Gateway</html>".into()));

    let error = publisher(&graph)
        .account(&UserToken("EAAlong".into()))
        .unwrap_err();

    assert_eq!(error.kind, PublisherErrorKind::Other);
    assert!(error.details.contains("502"), "{}", error.details);
}

#[test]
fn page_tokens_in_a_response_that_does_not_decode_never_reach_the_details() {
    let graph = FakeGraph::start(|_| {
        ok(
            r#"{"data":[{"access_token":"EAApage201","name":"Cats","id":201,"tasks":[]}],
              "paging":{"next":"https://graph.facebook.com/me/accounts?access_token=EAAnext999&after=x"}}"#,
        )
    });

    let error = publisher(&graph)
        .pages(&UserToken("EAAlong".into()))
        .unwrap_err();

    assert_eq!(error.kind, PublisherErrorKind::Other);
    for token in ["EAApage201", "EAAnext999", "EAAlong"] {
        assert!(!error.details.contains(token), "{}", error.details);
    }
    assert!(error.details.contains("<redacted>"), "{}", error.details);
}

#[test]
fn tokens_in_an_error_body_never_reach_the_details() {
    let graph = FakeGraph::start(|_| {
        (
            500,
            r#"{"oops":true,"access_token":"EAApage777","url":"/x?access_token=EAAother1&y=1"}"#
                .into(),
        )
    });

    let error = publisher(&graph)
        .pages(&UserToken("EAAlong".into()))
        .unwrap_err();

    for token in ["EAApage777", "EAAother1"] {
        assert!(!error.details.contains(token), "{}", error.details);
    }
}
