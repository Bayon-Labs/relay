//! The Graph API calls behind the Publisher port.

use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig};
use url::Url;
use vidpipe_core::{
    FacebookAccount, FacebookApp, ListedPage, LoginRequest, PageId, PageToken, Publisher,
    PublisherError, PublisherErrorKind, UserToken,
};

/// The Graph API version every call uses.
pub const GRAPH_API_VERSION: &str = "v27.0";

/// The permissions vidpipe asks for at login. In Development mode the app's
/// own admins get them without App Review.
pub const PERMISSIONS: [&str; 3] = [
    "pages_show_list",
    "pages_read_engagement",
    "pages_manage_posts",
];

/// Talks to the Graph API over HTTPS.
pub struct GraphPublisher {
    graph_url: String,
    agent: Agent,
}

impl Default for GraphPublisher {
    fn default() -> Self {
        Self::new()
    }
}

impl GraphPublisher {
    /// The real Graph API.
    pub fn new() -> Self {
        Self::with_graph_url(&format!("https://graph.facebook.com/{GRAPH_API_VERSION}"))
    }

    /// A Graph API at `graph_url`, such as a local fake in tests. It includes
    /// the version, like `https://graph.facebook.com/v27.0`.
    pub fn with_graph_url(graph_url: &str) -> Self {
        // ring, like the fetcher: GPUI already builds it, so there's one TLS
        // stack. It lacks post-quantum key exchange, which rustls deprecates
        // it for; that's an accepted trade-off here.
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let tls = TlsConfig::builder()
            // The Mac's own trust settings, as Safari uses them.
            .root_certs(RootCerts::PlatformVerifier)
            .unversioned_rustls_crypto_provider(provider)
            .build();
        let agent = Agent::config_builder()
            .tls_config(tls)
            .timeout_global(Some(Duration::from_secs(30)))
            .http_status_as_error(false)
            .build()
            .into();
        Self {
            graph_url: graph_url.trim_end_matches('/').to_owned(),
            agent,
        }
    }

    /// GETs `path` (or a full `paging.next` URL) and decodes the JSON body.
    /// `secrets` are scrubbed from any error details.
    fn get<T: for<'de> Deserialize<'de>>(
        &self,
        url: &str,
        query: &[(&str, &str)],
        secrets: &[&str],
        context: Context,
    ) -> Result<T, PublisherError> {
        let endpoint = endpoint_name(url);
        let mut request = self.agent.get(url);
        for (key, value) in query {
            request = request.query(*key, *value);
        }
        let mut response = request.call().map_err(|error| {
            PublisherError::new(
                PublisherErrorKind::Network,
                redact(&format!("GET {endpoint}: {error}"), secrets),
            )
        })?;
        let status = response.status().as_u16();
        let body = response.body_mut().read_to_string().map_err(|error| {
            PublisherError::new(
                PublisherErrorKind::Network,
                redact(
                    &format!("GET {endpoint}: reading the response: {error}"),
                    secrets,
                ),
            )
        })?;
        if (200..300).contains(&status) {
            return serde_json::from_str(&body).map_err(|error| {
                PublisherError::new(
                    PublisherErrorKind::Other,
                    redact(
                        &format!("GET {endpoint}: unexpected response ({error}): {body}"),
                        secrets,
                    ),
                )
            });
        }
        let error = match serde_json::from_str::<GraphErrorBody>(&body) {
            Ok(GraphErrorBody { error }) => PublisherError::new(
                classify(&error, context),
                format!(
                    "GET {endpoint}: HTTP {status}, Graph API error {}{} ({}): {} [fbtrace_id {}]",
                    error.code,
                    error
                        .error_subcode
                        .map(|s| format!("/{s}"))
                        .unwrap_or_default(),
                    error.kind,
                    error.message,
                    error.fbtrace_id,
                ),
            ),
            Err(_) => PublisherError::new(
                PublisherErrorKind::Other,
                format!("GET {endpoint}: HTTP {status}: {body}"),
            ),
        };
        Err(PublisherError::new(
            error.kind,
            redact(&error.details, secrets),
        ))
    }
}

impl Publisher for GraphPublisher {
    fn login_request(&mut self, app_id: &str, redirect_uri: &str) -> LoginRequest {
        let state = random_state();
        let mut url = Url::parse(&format!(
            "https://www.facebook.com/{GRAPH_API_VERSION}/dialog/oauth"
        ))
        .expect("the dialog URL is valid");
        url.query_pairs_mut()
            .append_pair("client_id", app_id)
            .append_pair("redirect_uri", redirect_uri)
            .append_pair("state", &state)
            .append_pair("response_type", "code")
            .append_pair("scope", &PERMISSIONS.join(","));
        LoginRequest {
            url: url.into(),
            state,
        }
    }

    fn exchange_code(
        &mut self,
        app: &FacebookApp,
        redirect_uri: &str,
        code: &str,
    ) -> Result<UserToken, PublisherError> {
        let response: TokenResponse = self.get(
            &format!("{}/oauth/access_token", self.graph_url),
            &[
                ("client_id", &app.app_id),
                ("redirect_uri", redirect_uri),
                ("client_secret", &app.app_secret),
                ("code", code),
            ],
            &[&app.app_secret, code],
            Context::CodeExchange,
        )?;
        Ok(UserToken(response.access_token))
    }

    fn exchange_for_long_lived(
        &mut self,
        app: &FacebookApp,
        short_lived: &UserToken,
    ) -> Result<UserToken, PublisherError> {
        let response: TokenResponse = self.get(
            &format!("{}/oauth/access_token", self.graph_url),
            &[
                ("grant_type", "fb_exchange_token"),
                ("client_id", &app.app_id),
                ("client_secret", &app.app_secret),
                ("fb_exchange_token", &short_lived.0),
            ],
            &[&app.app_secret, &short_lived.0],
            Context::Other,
        )?;
        Ok(UserToken(response.access_token))
    }

    fn account(&mut self, user_token: &UserToken) -> Result<FacebookAccount, PublisherError> {
        let me: Me = self.get(
            &format!("{}/me", self.graph_url),
            &[("fields", "id,name"), ("access_token", &user_token.0)],
            &[&user_token.0],
            Context::Other,
        )?;
        Ok(FacebookAccount {
            id: me.id,
            name: me.name,
        })
    }

    fn pages(&mut self, user_token: &UserToken) -> Result<Vec<ListedPage>, PublisherError> {
        let mut pages = Vec::new();
        let first_url = format!("{}/me/accounts", self.graph_url);
        let first_query = [
            ("fields", "id,name,tasks,access_token"),
            ("limit", "100"),
            ("access_token", user_token.0.as_str()),
        ];
        let mut next: Option<String> = None;
        loop {
            let response: Accounts = match &next {
                None => self.get(&first_url, &first_query, &[&user_token.0], Context::Other)?,
                // `paging.next` is a full URL that already carries the token.
                Some(url) => self.get(url, &[], &[&user_token.0], Context::Other)?,
            };
            pages.extend(response.data.into_iter().map(|page| ListedPage {
                id: PageId(page.id),
                name: page.name,
                tasks: page.tasks,
                token: page.access_token.map(PageToken),
            }));
            match response.paging.and_then(|p| p.next) {
                // Guard against a server that hands back the same page forever.
                Some(url) if next.as_deref() != Some(url.as_str()) => next = Some(url),
                _ => return Ok(pages),
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Context {
    /// Swapping the login code: a bad code is a code error, not a bad request.
    CodeExchange,
    Other,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
}

#[derive(Deserialize)]
struct Me {
    id: String,
    name: String,
}

#[derive(Deserialize)]
struct Accounts {
    #[serde(default)]
    data: Vec<AccountPage>,
    paging: Option<Paging>,
}

#[derive(Deserialize)]
struct AccountPage {
    id: String,
    name: String,
    #[serde(default)]
    tasks: Vec<String>,
    access_token: Option<String>,
}

#[derive(Deserialize)]
struct Paging {
    next: Option<String>,
}

#[derive(Deserialize)]
struct GraphErrorBody {
    error: GraphError,
}

/// A Graph API error, as described in "Handle Errors".
#[derive(Deserialize)]
struct GraphError {
    #[serde(default)]
    message: String,
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    code: u32,
    error_subcode: Option<u32>,
    #[serde(default)]
    fbtrace_id: String,
}

fn classify(error: &GraphError, context: Context) -> PublisherErrorKind {
    match error.code {
        101 => PublisherErrorKind::InvalidApp,
        1 if error.message.to_ascii_lowercase().contains("client secret") => {
            PublisherErrorKind::InvalidApp
        }
        100 if context == Context::CodeExchange => PublisherErrorKind::InvalidToken,
        102 | 190 | 463 | 467 => PublisherErrorKind::InvalidToken,
        10 | 200..=299 => PublisherErrorKind::PermissionMissing,
        4 | 17 | 32 | 341 | 613 | 80001 => PublisherErrorKind::RateLimited,
        _ => PublisherErrorKind::Other,
    }
}

/// The URL's path, without the query that carries tokens and the secret.
fn endpoint_name(url: &str) -> String {
    Url::parse(url)
        .map(|u| u.path().to_owned())
        .unwrap_or_else(|_| "Graph API".to_owned())
}

fn redact(details: &str, secrets: &[&str]) -> String {
    secrets
        .iter()
        .filter(|s| !s.is_empty())
        .fold(details.to_owned(), |text, secret| {
            text.replace(secret, "<redacted>")
        })
}

/// 32 random bytes, hex-encoded, for the login's `state`.
fn random_state() -> String {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("the OS random source is available");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
