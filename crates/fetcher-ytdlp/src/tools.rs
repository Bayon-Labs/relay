//! The tools manager: downloads yt-dlp and ffmpeg into vidpipe's support
//! directory, records their versions and updates them (ADR-0002).
//!
//! Layout under the support directory:
//!
//! ```text
//! tools/
//!   bin/yt-dlp, bin/ffmpeg   the installed tools
//!   tools.json               what's installed: version and release of each
//!   staging/                 downloads in progress; safe to delete
//! ```
//!
//! # Where the tools come from
//!
//! Each tool has a "latest" link that redirects to the newest release's file.
//! The release is the path segment just above that file in the redirect
//! target, so no release API (or API rate limit) is involved.
//!
//! - **yt-dlp**: the official GitHub releases,
//!   `github.com/yt-dlp/yt-dlp/releases/latest/download/<asset>`. The release
//!   is the version tag. Every download is checked against the release's
//!   `SHA2-256SUMS`.
//! - **ffmpeg on macOS**: Martin Riedl's build server, `ffmpeg.martin-riedl.de`.
//!   It's an actively maintained build service that publishes static, native
//!   Apple Silicon (arm64) builds of each FFmpeg release, and says its macOS
//!   builds are signed and notarized, so Gatekeeper accepts them. (evermeet.cx,
//!   the other well-known source, only builds for Intel.) Its
//!   `redirect/latest/macos/arm64/release/ffmpeg.zip` link redirects to the
//!   newest release build's zip.
//! - **ffmpeg on Linux** (development and CI only; vidpipe ships for macOS):
//!   the static builds published on GitHub by the `ffmpeg-static` project
//!   (`eugeneware/ffmpeg-static`), as a gzipped binary.
//!
//! A tool's version is what the installed binary itself reports.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use vidpipe_core::{Download, InstalledTool, Tool, ToolsError, ToolsErrorKind, ToolsManager};

/// How a tool's download is packaged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Packaging {
    /// The file is the binary itself.
    Plain,
    /// A gzipped binary.
    Gzip,
    /// A zip archive holding the binary, named after the tool.
    Zip,
}

/// Where one tool is downloaded from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolSource {
    /// A link that redirects to the latest release's file.
    pub latest_url: String,
    pub packaging: Packaging,
    /// The name of a SHA-256 sums file published beside the file, if any.
    pub checksums: Option<String>,
}

/// Where every tool is downloaded from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolSources {
    pub yt_dlp: ToolSource,
    pub ffmpeg: ToolSource,
}

impl ToolSources {
    /// The official sources for the platform vidpipe was built for, or `None`
    /// on a platform there are no builds for.
    pub fn for_this_platform() -> Option<Self> {
        let yt_dlp_asset = if cfg!(target_os = "macos") {
            "yt-dlp_macos"
        } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            "yt-dlp_linux"
        } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
            "yt-dlp_linux_aarch64"
        } else {
            return None;
        };
        let ffmpeg = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            ToolSource {
                latest_url:
                    "https://ffmpeg.martin-riedl.de/redirect/latest/macos/arm64/release/ffmpeg.zip"
                        .into(),
                packaging: Packaging::Zip,
                checksums: None,
            }
        } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
            ToolSource {
                latest_url:
                    "https://ffmpeg.martin-riedl.de/redirect/latest/macos/amd64/release/ffmpeg.zip"
                        .into(),
                packaging: Packaging::Zip,
                checksums: None,
            }
        } else {
            let arch = if cfg!(target_arch = "x86_64") {
                "x64"
            } else {
                "arm64"
            };
            ToolSource {
                latest_url: format!(
                    "https://github.com/eugeneware/ffmpeg-static/releases/latest/download/ffmpeg-linux-{arch}.gz"
                ),
                packaging: Packaging::Gzip,
                checksums: None,
            }
        };
        Some(Self {
            yt_dlp: ToolSource {
                latest_url: format!(
                    "https://github.com/yt-dlp/yt-dlp/releases/latest/download/{yt_dlp_asset}"
                ),
                packaging: Packaging::Plain,
                checksums: Some("SHA2-256SUMS".into()),
            },
            ffmpeg,
        })
    }

    fn get(&self, tool: Tool) -> &ToolSource {
        match tool {
            Tool::YtDlp => &self.yt_dlp,
            Tool::Ffmpeg => &self.ffmpeg,
        }
    }
}

/// The real [`ToolsManager`]: keeps yt-dlp and ffmpeg in `<support dir>/tools`.
pub struct ManagedTools {
    dir: PathBuf,
    sources: Option<ToolSources>,
    agent: ureq::Agent,
}

/// `tools.json`: what's installed.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Manifest {
    tools: BTreeMap<String, ManifestEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ManifestEntry {
    version: String,
    release: String,
}

impl ManagedTools {
    /// Manages the tools in `<support_dir>/tools`, from the official sources.
    pub fn new(support_dir: impl Into<PathBuf>) -> Self {
        Self::build(support_dir.into(), ToolSources::for_this_platform())
    }

    /// Manages the tools in `<support_dir>/tools`, from `sources`.
    pub fn with_sources(support_dir: impl Into<PathBuf>, sources: ToolSources) -> Self {
        Self::build(support_dir.into(), Some(sources))
    }

    fn build(support_dir: PathBuf, sources: Option<ToolSources>) -> Self {
        // ring rather than aws-lc: GPUI already builds ring. Its lack of
        // post-quantum key exchange doesn't matter for public downloads.
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let tls = ureq::tls::TlsConfig::builder()
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .unversioned_rustls_crypto_provider(provider)
            .build();
        let agent = ureq::Agent::config_builder()
            .tls_config(tls)
            // Redirects are followed by hand: the first one names the release.
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_recv_body(Some(Duration::from_secs(60)))
            .user_agent("vidpipe")
            .build()
            .new_agent();
        Self {
            dir: support_dir.join("tools"),
            sources,
            agent,
        }
    }

    /// Where `tool` is (or will be) installed. The Fetcher runs it from here.
    pub fn path(&self, tool: Tool) -> PathBuf {
        self.dir.join("bin").join(tool.name())
    }

    fn manifest_path(&self) -> PathBuf {
        self.dir.join("tools.json")
    }

    fn source(&self, tool: Tool) -> Result<&ToolSource, ToolsError> {
        self.sources.as_ref().map(|s| s.get(tool)).ok_or_else(|| {
            ToolsError::new(
                ToolsErrorKind::Download,
                format!(
                    "no {} build for {}-{}",
                    tool.name(),
                    std::env::consts::OS,
                    std::env::consts::ARCH
                ),
            )
        })
    }

    fn read_manifest(&self) -> Result<Manifest, ToolsError> {
        match fs::read(self.manifest_path()) {
            // A damaged manifest is treated as nothing installed, so the next
            // run reinstalls rather than failing for good.
            Ok(bytes) => Ok(serde_json::from_slice(&bytes).unwrap_or_default()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Manifest::default()),
            Err(e) => Err(disk(&self.manifest_path(), e)),
        }
    }

    fn write_manifest(&self, manifest: &Manifest) -> Result<(), ToolsError> {
        let path = self.manifest_path();
        let tmp = path.with_extension("json.tmp");
        let json = serde_json::to_vec_pretty(manifest).expect("manifest serializes");
        fs::write(&tmp, json).map_err(|e| disk(&tmp, e))?;
        fs::rename(&tmp, &path).map_err(|e| disk(&path, e))
    }

    /// Follows `source`'s latest link: the release and its file's URL.
    fn resolve_latest(&self, source: &ToolSource) -> Result<(String, String), ToolsError> {
        let response = self.agent.get(&source.latest_url).call().map_err(http)?;
        let status = response.status().as_u16();
        if !(300..400).contains(&status) {
            return Err(ToolsError::new(
                ToolsErrorKind::Download,
                format!(
                    "{} answered HTTP {status}, not a redirect",
                    source.latest_url
                ),
            ));
        }
        let location = response
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| {
                ToolsError::new(
                    ToolsErrorKind::Download,
                    format!("{} redirected without a Location", source.latest_url),
                )
            })?;
        let url = absolute(&source.latest_url, location);
        let release = release_of(&url).ok_or_else(|| {
            ToolsError::new(
                ToolsErrorKind::Download,
                format!("can't tell the release from {url}"),
            )
        })?;
        Ok((release, url))
    }

    /// GETs `url`, following redirects (to a CDN, say), and returns the body.
    fn get(&self, url: &str) -> Result<ureq::Body, ToolsError> {
        let mut url = url.to_owned();
        for _ in 0..10 {
            let response = self.agent.get(&url).call().map_err(http)?;
            let status = response.status().as_u16();
            if (300..400).contains(&status) {
                let location = response
                    .headers()
                    .get("location")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default()
                    .to_owned();
                url = absolute(&url, &location);
                continue;
            }
            if status != 200 {
                return Err(ToolsError::new(
                    ToolsErrorKind::Download,
                    format!("{url} answered HTTP {status}"),
                ));
            }
            return Ok(response.into_body());
        }
        Err(ToolsError::new(
            ToolsErrorKind::Download,
            format!("too many redirects from {url}"),
        ))
    }

    /// Downloads `url` to `dest`, reporting progress; returns its SHA-256.
    fn download(
        &self,
        url: &str,
        dest: &Path,
        progress: &mut dyn FnMut(Download),
    ) -> Result<String, ToolsError> {
        let body = self.get(url)?;
        let total = body.content_length();
        let mut reader = body.into_reader();
        let mut file = fs::File::create(dest).map_err(|e| disk(dest, e))?;
        let mut hasher = Sha256::new();
        let mut received = 0u64;
        let mut buf = vec![0u8; 64 * 1024];
        progress(Download { received, total });
        loop {
            let n = reader.read(&mut buf).map_err(|e| {
                ToolsError::new(
                    ToolsErrorKind::Download,
                    format!("download of {url} cut short: {e}"),
                )
            })?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n]).map_err(|e| disk(dest, e))?;
            hasher.update(&buf[..n]);
            received += n as u64;
            progress(Download { received, total });
        }
        file.sync_all().map_err(|e| disk(dest, e))?;
        if total.is_some_and(|t| t != received) {
            return Err(ToolsError::new(
                ToolsErrorKind::Download,
                format!("download of {url} cut short at {received} bytes"),
            ));
        }
        Ok(hex(&hasher.finalize()))
    }

    /// The SHA-256 published for the file at `url` in its sums file.
    fn published_checksum(&self, url: &str, sums_name: &str) -> Result<String, ToolsError> {
        let (dir, file) = url.rsplit_once('/').unwrap_or(("", url));
        let sums_url = format!("{dir}/{sums_name}");
        let mut sums = String::new();
        self.get(&sums_url)?
            .into_reader()
            .read_to_string(&mut sums)
            .map_err(|e| ToolsError::new(ToolsErrorKind::Download, format!("{sums_url}: {e}")))?;
        sums.lines()
            .filter_map(|line| line.split_once(char::is_whitespace))
            .find(|(_, name)| name.trim().trim_start_matches('*') == file)
            .map(|(sum, _)| sum.to_ascii_lowercase())
            .ok_or_else(|| {
                ToolsError::new(
                    ToolsErrorKind::Download,
                    format!("{sums_url} lists no checksum for {file}"),
                )
            })
    }
}

impl ToolsManager for ManagedTools {
    fn installed(&mut self, tool: Tool) -> Result<Option<InstalledTool>, ToolsError> {
        let manifest = self.read_manifest()?;
        let Some(entry) = manifest.tools.get(tool.name()) else {
            return Ok(None);
        };
        if !self.path(tool).is_file() {
            return Ok(None);
        }
        Ok(Some(InstalledTool {
            version: entry.version.clone(),
            release: entry.release.clone(),
        }))
    }

    fn latest_release(&mut self, tool: Tool) -> Result<String, ToolsError> {
        let source = self.source(tool)?;
        Ok(self.resolve_latest(source)?.0)
    }

    fn install(
        &mut self,
        tool: Tool,
        release: &str,
        progress: &mut dyn FnMut(Download),
    ) -> Result<InstalledTool, ToolsError> {
        let source = self.source(tool)?.clone();
        let (latest, url) = self.resolve_latest(&source)?;
        if latest != release {
            return Err(ToolsError::new(
                ToolsErrorKind::Download,
                format!(
                    "asked for {} {release}, but the latest is now {latest}",
                    tool.name()
                ),
            ));
        }

        let staging = self.dir.join("staging");
        let bin = self.dir.join("bin");
        for dir in [&staging, &bin] {
            fs::create_dir_all(dir).map_err(|e| disk(dir, e))?;
        }
        let file_name = url.rsplit('/').next().unwrap_or(tool.name());
        let downloaded = staging.join(format!("{}.download", tool.name()));
        let sha256 = self.download(&url, &downloaded, progress)?;
        if let Some(sums_name) = &source.checksums {
            let expected = self.published_checksum(&url, sums_name)?;
            if expected != sha256 {
                let _ = fs::remove_file(&downloaded);
                return Err(ToolsError::new(
                    ToolsErrorKind::Broken,
                    format!("checksum mismatch for {file_name}: expected {expected}, got {sha256}"),
                ));
            }
        }

        let unpacked = staging.join(tool.name());
        unpack(&downloaded, source.packaging, tool, &unpacked)?;
        let _ = fs::remove_file(&downloaded);
        make_runnable(&unpacked)?;
        let version = match run_version(tool, &unpacked) {
            Ok(version) => version,
            Err(error) => {
                let _ = fs::remove_file(&unpacked);
                return Err(error);
            }
        };

        let installed_path = self.path(tool);
        fs::rename(&unpacked, &installed_path).map_err(|e| disk(&installed_path, e))?;
        let mut manifest = self.read_manifest()?;
        manifest.tools.insert(
            tool.name().to_owned(),
            ManifestEntry {
                version: version.clone(),
                release: release.to_owned(),
            },
        );
        self.write_manifest(&manifest)?;
        Ok(InstalledTool {
            version,
            release: release.to_owned(),
        })
    }
}

/// The release a "latest" redirect points at: the path segment above the file.
fn release_of(url: &str) -> Option<String> {
    let path = url.split(['?', '#']).next()?;
    let mut segments = path.rsplit('/');
    segments.next()?;
    let release = segments.next()?;
    (!release.is_empty()).then(|| release.to_owned())
}

/// Resolves a Location header against the URL that sent it.
fn absolute(base: &str, location: &str) -> String {
    if location.contains("://") {
        return location.to_owned();
    }
    // scheme://host
    let origin_end = base
        .find("://")
        .and_then(|i| base[i + 3..].find('/').map(|j| i + 3 + j))
        .unwrap_or(base.len());
    if location.starts_with('/') {
        format!("{}{location}", &base[..origin_end])
    } else {
        let dir = base.rsplit_once('/').map_or(base, |(d, _)| d);
        format!("{dir}/{location}")
    }
}

fn unpack(
    downloaded: &Path,
    packaging: Packaging,
    tool: Tool,
    dest: &Path,
) -> Result<(), ToolsError> {
    let broken = |e: &dyn std::fmt::Display| {
        ToolsError::new(
            ToolsErrorKind::Broken,
            format!("couldn't unpack {}: {e}", tool.name()),
        )
    };
    match packaging {
        Packaging::Plain => fs::rename(downloaded, dest).map_err(|e| disk(dest, e)),
        Packaging::Gzip => {
            let file = fs::File::open(downloaded).map_err(|e| disk(downloaded, e))?;
            let mut out = fs::File::create(dest).map_err(|e| disk(dest, e))?;
            io::copy(&mut flate2::read::GzDecoder::new(file), &mut out).map_err(|e| broken(&e))?;
            Ok(())
        }
        Packaging::Zip => {
            let file = fs::File::open(downloaded).map_err(|e| disk(downloaded, e))?;
            let mut archive = zip::ZipArchive::new(file).map_err(|e| broken(&e))?;
            let index = (0..archive.len())
                .find(|&i| {
                    archive.by_index(i).is_ok_and(|entry| {
                        entry.is_file()
                            && entry
                                .name()
                                .is_ok_and(|name| name.rsplit('/').next() == Some(tool.name()))
                    })
                })
                .ok_or_else(|| broken(&format!("no {} in the archive", tool.name())))?;
            let mut entry = archive.by_index(index).map_err(|e| broken(&e))?;
            let mut out = fs::File::create(dest).map_err(|e| disk(dest, e))?;
            io::copy(&mut entry, &mut out).map_err(|e| broken(&e))?;
            Ok(())
        }
    }
}

/// Marks the binary executable and, on macOS, clears the quarantine flag so
/// Gatekeeper doesn't stop it running.
fn make_runnable(path: &Path) -> Result<(), ToolsError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).map_err(|e| disk(path, e))?;
    }
    #[cfg(target_os = "macos")]
    {
        // Fails harmlessly when the attribute isn't set.
        let _ = Command::new("/usr/bin/xattr")
            .args(["-d", "com.apple.quarantine"])
            .arg(path)
            .output();
    }
    Ok(())
}

/// Runs the tool to check it works, returning the version it reports.
fn run_version(tool: Tool, path: &Path) -> Result<String, ToolsError> {
    let arg = match tool {
        Tool::YtDlp => "--version",
        Tool::Ffmpeg => "-version",
    };
    let broken = |details: String| ToolsError::new(ToolsErrorKind::Broken, details);
    let output = run_fresh_binary(path, arg)
        .map_err(|e| broken(format!("couldn't run {} {arg}: {e}", tool.name())))?;
    if !output.status.success() {
        return Err(broken(format!(
            "{} {arg} failed ({}): {}",
            tool.name(),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let first_line = stdout.lines().next().unwrap_or_default().trim();
    let version = match first_line.strip_prefix("ffmpeg version ") {
        Some(rest) => rest.split_whitespace().next().unwrap_or_default(),
        None => first_line,
    };
    if version.is_empty() {
        return Err(broken(format!("{} {arg} printed no version", tool.name())));
    }
    Ok(version.to_owned())
}

/// Runs a just-written binary. Another thread forking at the moment the file
/// was still open for writing leaves a copy of that handle in its child until
/// the child execs, and Linux then refuses to run the file ("Text file busy")
/// for a moment. Retry briefly rather than call the tool broken.
fn run_fresh_binary(path: &Path, arg: &str) -> io::Result<std::process::Output> {
    let mut attempts = 0;
    loop {
        match Command::new(path).arg(arg).output() {
            Err(e) if e.raw_os_error() == Some(26) && attempts < 20 => {
                attempts += 1;
                std::thread::sleep(Duration::from_millis(50));
            }
            result => return result,
        }
    }
}

fn http(error: ureq::Error) -> ToolsError {
    let kind = match &error {
        ureq::Error::HostNotFound
        | ureq::Error::ConnectionFailed
        | ureq::Error::Timeout(_)
        | ureq::Error::Io(_)
        | ureq::Error::ConnectProxyFailed(_) => ToolsErrorKind::Offline,
        _ => ToolsErrorKind::Download,
    };
    ToolsError::new(kind, error.to_string())
}

fn disk(path: &Path, error: io::Error) -> ToolsError {
    ToolsError::new(ToolsErrorKind::Disk, format!("{}: {error}", path.display()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
