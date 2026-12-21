//! A local fake of the Graph API: answers from a script and records every
//! request. Response bodies follow the samples in Meta's docs (v27.0).

// Each test file uses a different part of the fake.
#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::thread;

#[derive(Debug, Clone)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub query: HashMap<String, String>,
    /// Header names in lower case.
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
    /// The fake's own base URL, for `paging.next` links.
    pub base_url: String,
}

type Handler = dyn Fn(&Request) -> (u16, String) + Send + Sync;

pub struct FakeGraph {
    pub base_url: String,
    requests: Arc<Mutex<Vec<Request>>>,
}

impl FakeGraph {
    /// Starts the server on a free local port, answering with `handler`.
    pub fn start(handler: impl Fn(&Request) -> (u16, String) + Send + Sync + 'static) -> Self {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let base_url = format!("http://{}/v27.0", server.server_addr().to_ip().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded = requests.clone();
        let own_base_url = base_url.clone();
        let handler: Arc<Handler> = Arc::new(handler);
        thread::spawn(move || {
            for mut request in server.incoming_requests() {
                let mut body = Vec::new();
                let _ = std::io::Read::read_to_end(request.as_reader(), &mut body);
                let headers = request
                    .headers()
                    .iter()
                    .map(|h| {
                        (
                            h.field.as_str().as_str().to_ascii_lowercase(),
                            h.value.as_str().to_owned(),
                        )
                    })
                    .collect();
                let url = url::Url::parse(&format!("http://fake{}", request.url())).unwrap();
                let recorded_request = Request {
                    method: request.method().to_string(),
                    path: url.path().to_owned(),
                    query: url.query_pairs().into_owned().collect(),
                    headers,
                    body,
                    base_url: own_base_url.clone(),
                };
                recorded.lock().unwrap().push(recorded_request.clone());
                let (status, body) = handler(&recorded_request);
                let header =
                    tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap();
                let response = tiny_http::Response::from_string(body)
                    .with_status_code(status)
                    .with_header(header);
                let _ = request.respond(response);
            }
        });
        Self { base_url, requests }
    }

    /// The server's address without the Graph API version, like
    /// `http://127.0.0.1:1234`, standing in for rupload.facebook.com.
    pub fn origin(&self) -> String {
        self.base_url.trim_end_matches("/v27.0").to_owned()
    }

    pub fn requests(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }

    /// The only request made.
    pub fn only_request(&self) -> Request {
        let requests = self.requests();
        assert_eq!(requests.len(), 1, "{requests:?}");
        requests[0].clone()
    }
}

pub fn ok(body: &str) -> (u16, String) {
    (200, body.to_owned())
}

/// A Graph API error body, as in "Handle Errors" in Meta's docs.
pub fn graph_error(status: u16, code: u32, kind: &str, message: &str) -> (u16, String) {
    (
        status,
        format!(
            r#"{{"error":{{"message":"{message}","type":"{kind}","code":{code},"fbtrace_id":"EJplcsCHuLu"}}}}"#
        ),
    )
}
