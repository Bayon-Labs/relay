//! Contract tests for the tools manager: the real `ManagedTools` against a
//! local fake release server that scripts what GitHub's (and the ffmpeg
//! build host's) "latest" redirects and downloads look like.
//!
//! The "tools" served here are tiny shell scripts that print a version the
//! way yt-dlp and ffmpeg do, so these run on any Unix without the network.
#![cfg(unix)]

use std::collections::HashMap;
use std::io::Write as _;
use std::net::TcpListener;
use std::path::Path;
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};
use vidpipe_core::{Download, InstalledTool, Tool, ToolsErrorKind, ToolsManager};
use vidpipe_fetcher_ytdlp::tools::{ManagedTools, Packaging, ToolSource, ToolSources};

const YT_DLP_SCRIPT: &str = "#!/bin/sh\necho 2026.12.12\n";
const FFMPEG_SCRIPT: &str = "#!/bin/sh\necho 'ffmpeg version 8.0.1 Copyright (c) 2000-2025 the FFmpeg developers'\necho 'built with Apple clang'\n";

/// A local HTTP server answering scripted paths.
struct FakeReleases {
    base: String,
    routes: Arc<Mutex<HashMap<String, Reply>>>,
}

#[derive(Clone)]
enum Reply {
    Redirect(String),
    Body(Vec<u8>),
    Status(u16),
}

impl FakeReleases {
    fn start() -> Self {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let base = format!("http://{}", server.server_addr().to_ip().unwrap());
        let routes: Arc<Mutex<HashMap<String, Reply>>> = Arc::default();
        let served = routes.clone();
        let base_for_thread = base.clone();
        std::thread::spawn(move || {
            for request in server.incoming_requests() {
                let reply = served.lock().unwrap().get(request.url()).cloned();
                let _ = match reply {
                    Some(Reply::Redirect(path)) => {
                        let location = format!("{base_for_thread}{path}");
                        request.respond(tiny_http::Response::empty(302).with_header(
                            tiny_http::Header::from_bytes("Location", location).unwrap(),
                        ))
                    }
                    Some(Reply::Body(body)) => {
                        request.respond(tiny_http::Response::from_data(body))
                    }
                    Some(Reply::Status(code)) => request.respond(tiny_http::Response::empty(code)),
                    None => request.respond(tiny_http::Response::empty(404)),
                };
            }
        });
        Self { base, routes }
    }

    fn route(&self, path: &str, reply: Reply) {
        self.routes.lock().unwrap().insert(path.to_owned(), reply);
    }

    /// Publishes a yt-dlp release the way GitHub serves one: a "latest"
    /// link redirecting to the tagged file, with a SHA2-256SUMS file beside it.
    fn publish_yt_dlp(&self, tag: &str, script: &str) {
        self.route(
            "/yt-dlp/latest/yt-dlp",
            Reply::Redirect(format!("/yt-dlp/download/{tag}/yt-dlp")),
        );
        self.route(
            &format!("/yt-dlp/download/{tag}/yt-dlp"),
            Reply::Body(script.as_bytes().to_vec()),
        );
        let sum = hex(&Sha256::digest(script.as_bytes()));
        self.route(
            &format!("/yt-dlp/download/{tag}/SHA2-256SUMS"),
            Reply::Body(format!("{sum}  yt-dlp.exe\n{sum}  yt-dlp\n").into_bytes()),
        );
    }

    /// Publishes an ffmpeg build as a zip holding the `ffmpeg` binary.
    fn publish_ffmpeg_zip(&self, release: &str, script: &str) {
        self.route(
            "/ffmpeg/latest/ffmpeg.zip",
            Reply::Redirect(format!("/ffmpeg/download/{release}/ffmpeg.zip")),
        );
        self.route(
            &format!("/ffmpeg/download/{release}/ffmpeg.zip"),
            Reply::Body(zip_of("ffmpeg", script)),
        );
    }

    fn sources(&self) -> ToolSources {
        ToolSources {
            yt_dlp: ToolSource {
                latest_url: format!("{}/yt-dlp/latest/yt-dlp", self.base),
                packaging: Packaging::Plain,
                checksums: Some("SHA2-256SUMS".into()),
            },
            ffmpeg: ToolSource {
                latest_url: format!("{}/ffmpeg/latest/ffmpeg.zip", self.base),
                packaging: Packaging::Zip,
                checksums: None,
            },
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn zip_of(name: &str, contents: &str) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.start_file(name, zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(contents.as_bytes()).unwrap();
    zip.finish().unwrap().into_inner()
}

fn gzip_of(contents: &str) -> Vec<u8> {
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(contents.as_bytes()).unwrap();
    gz.finish().unwrap()
}

fn install(
    tools: &mut ManagedTools,
    tool: Tool,
) -> (
    Result<InstalledTool, vidpipe_core::ToolsError>,
    Vec<Download>,
) {
    let release = tools.latest_release(tool).unwrap();
    let mut progress = Vec::new();
    let result = tools.install(tool, &release, &mut |d| progress.push(d));
    (result, progress)
}

fn run(path: &Path, arg: &str) -> String {
    let out = std::process::Command::new(path).arg(arg).output().unwrap();
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn a_new_support_directory_has_no_tools_installed() {
    let server = FakeReleases::start();
    let dir = tempfile::tempdir().unwrap();
    let mut tools = ManagedTools::with_sources(dir.path(), server.sources());

    assert_eq!(tools.installed(Tool::YtDlp).unwrap(), None);
    assert_eq!(tools.installed(Tool::Ffmpeg).unwrap(), None);
}

#[test]
fn the_latest_release_is_read_from_where_the_latest_link_redirects() {
    let server = FakeReleases::start();
    server.publish_yt_dlp("2026.12.12", YT_DLP_SCRIPT);
    server.publish_ffmpeg_zip("1765000000_8.0.1", FFMPEG_SCRIPT);
    let dir = tempfile::tempdir().unwrap();
    let mut tools = ManagedTools::with_sources(dir.path(), server.sources());

    assert_eq!(tools.latest_release(Tool::YtDlp).unwrap(), "2026.12.12");
    assert_eq!(
        tools.latest_release(Tool::Ffmpeg).unwrap(),
        "1765000000_8.0.1"
    );
}

#[test]
fn installing_yt_dlp_verifies_its_checksum_and_records_the_version_it_reports() {
    let server = FakeReleases::start();
    server.publish_yt_dlp("2026.12.12", YT_DLP_SCRIPT);
    let dir = tempfile::tempdir().unwrap();
    let mut tools = ManagedTools::with_sources(dir.path(), server.sources());

    let (result, progress) = install(&mut tools, Tool::YtDlp);

    let expected = InstalledTool {
        version: "2026.12.12".into(),
        release: "2026.12.12".into(),
    };
    assert_eq!(result.unwrap(), expected);
    let size = YT_DLP_SCRIPT.len() as u64;
    assert_eq!(
        progress.last(),
        Some(&Download {
            received: size,
            total: Some(size)
        })
    );
    let path = tools.path(Tool::YtDlp);
    assert!(path.starts_with(dir.path()));
    assert_eq!(run(&path, "--version"), "2026.12.12\n");
    // Recorded: a fresh manager on the same directory sees it.
    let mut reopened = ManagedTools::with_sources(dir.path(), server.sources());
    assert_eq!(reopened.installed(Tool::YtDlp).unwrap(), Some(expected));
}

#[test]
fn installing_ffmpeg_unpacks_it_from_a_zip_and_reads_its_version() {
    let server = FakeReleases::start();
    server.publish_ffmpeg_zip("1765000000_8.0.1", FFMPEG_SCRIPT);
    let dir = tempfile::tempdir().unwrap();
    let mut tools = ManagedTools::with_sources(dir.path(), server.sources());

    let (result, _) = install(&mut tools, Tool::Ffmpeg);

    assert_eq!(
        result.unwrap(),
        InstalledTool {
            version: "8.0.1".into(),
            release: "1765000000_8.0.1".into(),
        }
    );
    assert!(run(&tools.path(Tool::Ffmpeg), "-version").starts_with("ffmpeg version 8.0.1"));
}

#[test]
fn a_gzipped_tool_is_unpacked() {
    let server = FakeReleases::start();
    server.route(
        "/ffmpeg/latest/ffmpeg-linux-x64.gz",
        Reply::Redirect("/ffmpeg/download/b6.1.1/ffmpeg-linux-x64.gz".into()),
    );
    server.route(
        "/ffmpeg/download/b6.1.1/ffmpeg-linux-x64.gz",
        Reply::Body(gzip_of(FFMPEG_SCRIPT)),
    );
    let mut sources = server.sources();
    sources.ffmpeg = ToolSource {
        latest_url: format!("{}/ffmpeg/latest/ffmpeg-linux-x64.gz", server.base),
        packaging: Packaging::Gzip,
        checksums: None,
    };
    let dir = tempfile::tempdir().unwrap();
    let mut tools = ManagedTools::with_sources(dir.path(), sources);

    let (result, _) = install(&mut tools, Tool::Ffmpeg);

    assert_eq!(result.unwrap().version, "8.0.1");
}

#[test]
fn an_update_replaces_the_installed_copy() {
    let server = FakeReleases::start();
    server.publish_yt_dlp("2026.11.01", "#!/bin/sh\necho 2026.11.01\n");
    let dir = tempfile::tempdir().unwrap();
    let mut tools = ManagedTools::with_sources(dir.path(), server.sources());
    install(&mut tools, Tool::YtDlp).0.unwrap();

    server.publish_yt_dlp("2026.12.12", YT_DLP_SCRIPT);
    let (result, _) = install(&mut tools, Tool::YtDlp);

    assert_eq!(result.unwrap().version, "2026.12.12");
    assert_eq!(
        tools.installed(Tool::YtDlp).unwrap().unwrap().version,
        "2026.12.12"
    );
    assert_eq!(run(&tools.path(Tool::YtDlp), "--version"), "2026.12.12\n");
}

#[test]
fn a_download_that_fails_its_checksum_is_broken_and_the_old_copy_is_kept() {
    let server = FakeReleases::start();
    server.publish_yt_dlp("2026.11.01", "#!/bin/sh\necho 2026.11.01\n");
    let dir = tempfile::tempdir().unwrap();
    let mut tools = ManagedTools::with_sources(dir.path(), server.sources());
    install(&mut tools, Tool::YtDlp).0.unwrap();

    server.publish_yt_dlp("2026.12.12", YT_DLP_SCRIPT);
    server.route(
        "/yt-dlp/download/2026.12.12/yt-dlp",
        Reply::Body(b"tampered".to_vec()),
    );
    let error = install(&mut tools, Tool::YtDlp).0.unwrap_err();

    assert_eq!(error.kind, ToolsErrorKind::Broken);
    assert!(error.details.contains("checksum"), "{}", error.details);
    assert_eq!(
        tools.installed(Tool::YtDlp).unwrap().unwrap().version,
        "2026.11.01"
    );
    assert_eq!(run(&tools.path(Tool::YtDlp), "--version"), "2026.11.01\n");
}

#[test]
fn a_tool_that_will_not_run_is_broken_and_not_recorded() {
    let server = FakeReleases::start();
    server.publish_yt_dlp("2026.12.12", "#!/bin/sh\necho 'Killed' >&2\nexit 137\n");
    let dir = tempfile::tempdir().unwrap();
    let mut tools = ManagedTools::with_sources(dir.path(), server.sources());

    let error = install(&mut tools, Tool::YtDlp).0.unwrap_err();

    assert_eq!(error.kind, ToolsErrorKind::Broken);
    assert!(error.details.contains("Killed"), "{}", error.details);
    assert_eq!(tools.installed(Tool::YtDlp).unwrap(), None);
}

#[test]
fn a_server_error_is_a_download_failure() {
    let server = FakeReleases::start();
    server.route("/yt-dlp/latest/yt-dlp", Reply::Status(503));
    let dir = tempfile::tempdir().unwrap();
    let mut tools = ManagedTools::with_sources(dir.path(), server.sources());

    let error = tools.latest_release(Tool::YtDlp).unwrap_err();

    assert_eq!(error.kind, ToolsErrorKind::Download);
    assert!(error.details.contains("503"), "{}", error.details);
}

#[test]
fn an_unreachable_server_is_offline() {
    // A port nothing listens on.
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let unreachable = ToolSource {
        latest_url: format!("http://127.0.0.1:{port}/latest/yt-dlp"),
        packaging: Packaging::Plain,
        checksums: None,
    };
    let sources = ToolSources {
        yt_dlp: unreachable.clone(),
        ffmpeg: unreachable,
    };
    let dir = tempfile::tempdir().unwrap();
    let mut tools = ManagedTools::with_sources(dir.path(), sources);

    let error = tools.latest_release(Tool::YtDlp).unwrap_err();

    assert_eq!(error.kind, ToolsErrorKind::Offline);
}
