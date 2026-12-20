//! The Graph API calls behind the Publisher port.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde::Deserialize;
use ureq::http::Response;
use ureq::tls::{RootCerts, TlsConfig};
use ureq::{Agent, Body, SendBody};
use url::Url;
use vidpipe_core::{
    FacebookAccount, FacebookApp, ListedPage, LoginRequest, PageId, PageToken, PostedVideo,
    Publisher, PublisherError, PublisherErrorKind, UploadProgress, UploadSession, UserToken,
    VideoUploader,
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
    /// Where Page Videos are posted: Meta's guide sends them to
    /// graph-video.facebook.com.
    video_url: String,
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
        Self {
            video_url: format!("https://graph-video.facebook.com/{GRAPH_API_VERSION}"),
            ..Self::with_graph_url(&format!("https://graph.facebook.com/{GRAPH_API_VERSION}"))
        }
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
        let graph_url = graph_url.trim_end_matches('/').to_owned();
        Self {
            video_url: graph_url.clone(),
            graph_url,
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
        decode(&format!("GET {endpoint}"), request.call(), secrets, context)
    }
}

/// Decodes a Graph API (or rupload) response to `call`, such as
/// `GET /me`. `secrets` are scrubbed from any error details.
fn decode<T: for<'de> Deserialize<'de>>(
    call: &str,
    result: Result<Response<Body>, ureq::Error>,
    secrets: &[&str],
    context: Context,
) -> Result<T, PublisherError> {
    let mut response = result.map_err(|error| {
        PublisherError::new(
            PublisherErrorKind::Network,
            redact(&format!("{call}: {error}"), secrets),
        )
    })?;
    let status = response.status().as_u16();
    let body = response.body_mut().read_to_string().map_err(|error| {
        PublisherError::new(
            PublisherErrorKind::Network,
            redact(&format!("{call}: reading the response: {error}"), secrets),
        )
    })?;
    if (200..300).contains(&status) {
        return serde_json::from_str(&body).map_err(|error| {
            PublisherError::new(
                PublisherErrorKind::Other,
                redact(
                    &format!("{call}: unexpected response ({error}): {body}"),
                    secrets,
                ),
            )
        });
    }
    let error = match serde_json::from_str::<GraphErrorBody>(&body) {
        Ok(GraphErrorBody { error }) => PublisherError::new(
            classify(&error, context),
            format!(
                "{call}: HTTP {status}, Graph API error {}{} ({}): {} [fbtrace_id {}]",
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
        // rupload answers with `debug_info` instead.
        Err(_) => PublisherError::new(
            PublisherErrorKind::Other,
            format!("{call}: HTTP {status}: {body}"),
        ),
    };
    Err(PublisherError::new(
        error.kind,
        redact(&error.details, secrets),
    ))
}

/// Reads a file, reporting how many of its bytes have been read in all.
struct Counted<'a> {
    file: File,
    sent: u64,
    total: u64,
    progress: &'a mut dyn FnMut(UploadProgress),
}

impl Read for Counted<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.file.read(buf)?;
        if n > 0 {
            self.sent += n as u64;
            (self.progress)(UploadProgress {
                sent: self.sent,
                total: self.total,
            });
        }
        Ok(n)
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

    fn start_reel(
        &mut self,
        page: &PageId,
        token: &PageToken,
    ) -> Result<UploadSession, PublisherError> {
        let path = format!("/{}/video_reels", page.0);
        let body = serde_json::json!({ "upload_phase": "start", "access_token": token.0 });
        let result = self
            .agent
            .post(&format!("{}{path}", self.graph_url))
            .content_type("application/json")
            .send(body.to_string());
        let started: StartedReel = decode(
            &format!("POST {path} (start)"),
            result,
            &[&token.0],
            Context::Other,
        )?;
        Ok(UploadSession {
            video_id: started.video_id,
            upload_url: started.upload_url,
        })
    }

    fn upload_video(
        &mut self,
        session: &UploadSession,
        token: &PageToken,
        file: &Path,
        offset: u64,
        progress: &mut dyn FnMut(UploadProgress),
    ) -> Result<(), PublisherError> {
        let call = format!("POST {}", endpoint_name(&session.upload_url));
        let unreadable = |error: std::io::Error| {
            PublisherError::new(
                PublisherErrorKind::Other,
                format!("{call}: reading {}: {error}", file.display()),
            )
        };
        let mut opened = File::open(file).map_err(unreadable)?;
        let total = opened.metadata().map_err(unreadable)?.len();
        let offset = offset.min(total);
        opened.seek(SeekFrom::Start(offset)).map_err(unreadable)?;
        let mut body = Counted {
            file: opened,
            sent: offset,
            total,
            progress,
        };
        let result = self
            .agent
            .post(&session.upload_url)
            .header("Authorization", &format!("OAuth {}", token.0))
            .header("offset", &offset.to_string())
            .header("file_size", &total.to_string())
            .header("Content-Length", &(total - offset).to_string())
            .content_type("application/octet-stream")
            .config()
            // A large video takes longer than other calls' 30 seconds.
            .timeout_global(None)
            .build()
            .send(SendBody::from_reader(&mut body));
        let done: Success = decode(&call, result, &[&token.0], Context::Other)?;
        if !done.success {
            return Err(PublisherError::new(
                PublisherErrorKind::Other,
                format!("{call}: Facebook didn't confirm the upload"),
            ));
        }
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
        let path = format!("/{}/video_reels", page.0);
        let mut request = self
            .agent
            .post(&format!("{}{path}", self.graph_url))
            .query("access_token", &token.0)
            .query("video_id", &session.video_id)
            .query("upload_phase", "finish");
        // A scheduled Reel: Facebook holds it until `scheduled_publish_time`.
        request = match scheduled_for {
            Some(at) => request
                .query("video_state", "SCHEDULED")
                .query("scheduled_publish_time", unix_seconds(at)),
            None => request.query("video_state", "PUBLISHED"),
        };
        let result = request.query("description", description).send_empty();
        let done: Success = decode(
            &format!("POST {path} (finish)"),
            result,
            &[&token.0],
            Context::ReelPublish,
        )?;
        if !done.success {
            return Err(PublisherError::new(
                PublisherErrorKind::Other,
                format!("POST {path} (finish): Facebook didn't confirm the Reel was published"),
            ));
        }
        // The Reel is up; if its permalink can't be read yet, its address is
        // still known.
        let fallback = format!("https://www.facebook.com/reel/{}", session.video_id);
        let permalink = self
            .get::<Permalink>(
                &format!("{}/{}", self.graph_url, session.video_id),
                &[("fields", "permalink_url"), ("access_token", &token.0)],
                &[&token.0],
                Context::Other,
            )
            .ok()
            .and_then(|p| p.permalink_url)
            .filter(|url| !url.is_empty());
        Ok(match permalink {
            Some(url) if url.starts_with('/') => format!("https://www.facebook.com{url}"),
            Some(url) => url,
            None => fallback,
        })
    }

    fn find_reel_post(
        &mut self,
        token: &PageToken,
        video_id: &str,
    ) -> Result<Option<String>, PublisherError> {
        // A video's `status.publishing_phase` is `not_started` until its
        // finish went through ("Reels Publishing API", checking upload status).
        let video: VideoStatus = self.get(
            &format!("{}/{video_id}", self.graph_url),
            &[
                ("fields", "status,permalink_url"),
                ("access_token", &token.0),
            ],
            &[&token.0],
            Context::Other,
        )?;
        let phase = video
            .status
            .and_then(|s| s.publishing_phase)
            .map(|p| p.status)
            .unwrap_or_default();
        if phase.is_empty() || phase == "not_started" {
            return Ok(None);
        }
        Ok(Some(
            match video.permalink_url.filter(|url| !url.is_empty()) {
                Some(url) if url.starts_with('/') => format!("https://www.facebook.com{url}"),
                Some(url) => url,
                None => format!("https://www.facebook.com/reel/{video_id}"),
            },
        ))
    }

    // The Page Video flow follows "Publish Videos to a Facebook Page"
    // (https://developers.facebook.com/docs/video-api/guides/publishing/,
    // checked 2026-12-20): the Resumable Upload API (POST /{app-id}/uploads,
    // then POST /upload:{session} with `file_offset`, both with a user token)
    // gives a file handle, which POST /{page-id}/videos publishes as
    // `fbuploader_video_file_chunk` with the Page token.

    fn start_video_upload(
        &mut self,
        uploader: &VideoUploader,
        file_name: &str,
        file_length: u64,
    ) -> Result<String, PublisherError> {
        let path = format!("/{}/uploads", uploader.app_id);
        let result = self
            .agent
            .post(&format!("{}{path}", self.graph_url))
            .query("file_name", file_name)
            .query("file_length", file_length.to_string())
            .query("file_type", "video/mp4")
            .query("access_token", &uploader.user_token.0)
            .send_empty();
        let started: StartedUpload = decode(
            &format!("POST {path}"),
            result,
            &[&uploader.user_token.0],
            Context::Other,
        )?;
        Ok(started.id)
    }

    fn upload_video_file(
        &mut self,
        uploader: &VideoUploader,
        session: &str,
        file: &Path,
        offset: u64,
        progress: &mut dyn FnMut(UploadProgress),
    ) -> Result<String, PublisherError> {
        let call = "POST /upload:<session>".to_owned();
        let unreadable = |error: std::io::Error| {
            PublisherError::new(
                PublisherErrorKind::Other,
                format!("{call}: reading {}: {error}", file.display()),
            )
        };
        let mut opened = File::open(file).map_err(unreadable)?;
        let total = opened.metadata().map_err(unreadable)?.len();
        let offset = offset.min(total);
        opened.seek(SeekFrom::Start(offset)).map_err(unreadable)?;
        let mut body = Counted {
            file: opened,
            sent: offset,
            total,
            progress,
        };
        let token = &uploader.user_token.0;
        let result = self
            .agent
            .post(&format!("{}/{session}", self.graph_url))
            .header("Authorization", &format!("OAuth {token}"))
            .header("file_offset", &offset.to_string())
            .header("Content-Length", &(total - offset).to_string())
            .content_type("application/octet-stream")
            .config()
            // A large video takes longer than other calls' 30 seconds.
            .timeout_global(None)
            .build()
            .send(SendBody::from_reader(&mut body));
        let uploaded: UploadedFile = decode(&call, result, &[token], Context::Other)?;
        Ok(uploaded.h)
    }

    fn post_page_video(
        &mut self,
        page: &PageId,
        token: &PageToken,
        file_handle: &str,
        description: &str,
        scheduled_for: Option<SystemTime>,
    ) -> Result<PostedVideo, PublisherError> {
        let path = format!("/{}/videos", page.0);
        let mut form = vec![
            ("access_token", token.0.clone()),
            ("description", description.to_owned()),
            ("fbuploader_video_file_chunk", file_handle.to_owned()),
        ];
        // A scheduled Page Video is posted unpublished; Facebook publishes
        // it at `scheduled_publish_time`.
        if let Some(at) = scheduled_for {
            form.push(("published", "false".to_owned()));
            form.push(("scheduled_publish_time", unix_seconds(at)));
        }
        let result = self
            .agent
            .post(&format!("{}{path}", self.video_url))
            .send_form(form.iter().map(|(k, v)| (*k, v.as_str())));
        let posted: PostedId =
            decode(&format!("POST {path}"), result, &[&token.0], Context::Other)?;
        let fallback = format!("https://www.facebook.com/{}/videos/{}", page.0, posted.id);
        let permalink = self
            .get::<Permalink>(
                &format!("{}/{}", self.graph_url, posted.id),
                &[("fields", "permalink_url"), ("access_token", &token.0)],
                &[&token.0],
                Context::Other,
            )
            .ok()
            .and_then(|p| p.permalink_url)
            .filter(|url| !url.is_empty());
        Ok(PostedVideo {
            link: match permalink {
                Some(url) if url.starts_with('/') => format!("https://www.facebook.com{url}"),
                Some(url) => url,
                None => fallback,
            },
            video_id: posted.id,
        })
    }
}

/// A time as the Graph API's `scheduled_publish_time`: Unix seconds.
fn unix_seconds(at: SystemTime) -> String {
    at.duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
        .to_string()
}

#[derive(Deserialize)]
struct StartedUpload {
    id: String,
}

#[derive(Deserialize)]
struct UploadedFile {
    h: String,
}

#[derive(Deserialize)]
struct PostedId {
    id: String,
}

#[derive(Deserialize)]
struct StartedReel {
    video_id: String,
    upload_url: String,
}

#[derive(Deserialize)]
struct Success {
    #[serde(default)]
    success: bool,
}

#[derive(Deserialize)]
struct VideoStatus {
    status: Option<StatusPhases>,
    permalink_url: Option<String>,
}

#[derive(Deserialize)]
struct StatusPhases {
    publishing_phase: Option<Phase>,
}

#[derive(Deserialize)]
struct Phase {
    #[serde(default)]
    status: String,
}

#[derive(Deserialize)]
struct Permalink {
    permalink_url: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Context {
    /// Swapping the login code: a bad code is a code error, not a bad request.
    CodeExchange,
    /// Publishing a Reel (the `finish` phase), where Facebook enforces the
    /// daily Reel limit: a rate limit there means the limit is reached.
    ReelPublish,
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
    // "Reels API is limited to 30 API-published posts within a 24-hour moving
    // period. This limit is enforced on the POST /{page_id}/video_reels
    // endpoint when attempting to publish a reel."
    // (https://developers.facebook.com/docs/video-api/guides/reels-publishing/)
    // Meta doesn't document the error code, so any throttling code there, or
    // a message about a limit, is taken as the daily Reel limit.
    let message = error.message.to_ascii_lowercase();
    let about_a_post_limit =
        message.contains("limit") && ["reel", "post", "24"].iter().any(|w| message.contains(w));
    if context == Context::ReelPublish
        && (matches!(error.code, 4 | 9 | 17 | 32 | 341 | 613 | 80001) || about_a_post_limit)
    {
        return PublisherErrorKind::ReelLimitReached;
    }
    match error.code {
        101 => PublisherErrorKind::InvalidApp,
        1 if error.message.to_ascii_lowercase().contains("client secret") => {
            PublisherErrorKind::InvalidApp
        }
        100 if context == Context::CodeExchange => PublisherErrorKind::InvalidToken,
        102 | 190 | 463 | 467 => PublisherErrorKind::InvalidToken,
        10 | 200..=299 => PublisherErrorKind::PermissionMissing,
        4 | 17 | 32 | 341 | 613 | 80001..=80014 => PublisherErrorKind::RateLimited,
        // Video API errors: 35x/38x/39x are problems with the video file or
        // its upload (format, length, size, corruption), 6000-6099 are video
        // upload failures, and 1363xxx subcodes are Reels-specific refusals
        // such as duration or aspect ratio. 368 is a policy block.
        350..=399 | 6000..=6099 => PublisherErrorKind::VideoRejected,
        _ if error
            .error_subcode
            .is_some_and(|s| (1_363_000..1_364_000).contains(&s)) =>
        {
            PublisherErrorKind::VideoRejected
        }
        _ => PublisherErrorKind::Other,
    }
}

/// The URL's path, without the query that carries tokens and the secret.
fn endpoint_name(url: &str) -> String {
    Url::parse(url)
        .map(|u| u.path().to_owned())
        .unwrap_or_else(|_| "Graph API".to_owned())
}

/// Scrubs `secrets` from `details`, and any `access_token` value by pattern
/// (a JSON field or a query parameter), so tokens Facebook sent back, such as
/// Page tokens, never reach "Show details" either.
fn redact(details: &str, secrets: &[&str]) -> String {
    let text = secrets
        .iter()
        .filter(|s| !s.is_empty())
        .fold(details.to_owned(), |text, secret| {
            text.replace(secret, "<redacted>")
        });
    redact_access_tokens(&text)
}

fn redact_access_tokens(text: &str) -> String {
    const KEY: &str = "access_token";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(KEY) {
        let (before, after) = rest.split_at(at + KEY.len());
        out.push_str(before);
        // `access_token=value` or `"access_token": "value"`.
        let separator = after.trim_start_matches('"').trim_start();
        let Some(value) = separator
            .strip_prefix('=')
            .or_else(|| separator.strip_prefix(':'))
        else {
            rest = after;
            continue;
        };
        let value = value.trim_start().trim_start_matches('"');
        let end = value
            .find(|c: char| matches!(c, '"' | '&' | '\'' | ',' | '}' | '#') || c.is_whitespace())
            .unwrap_or(value.len());
        out.push_str(&after[..after.len() - value.len()]);
        if end > 0 {
            out.push_str("<redacted>");
        }
        rest = &value[end..];
    }
    out.push_str(rest);
    out
}

/// 32 random bytes, hex-encoded, for the login's `state`.
fn random_state() -> String {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("the OS random source is available");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
