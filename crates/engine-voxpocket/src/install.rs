//! Downloads the models the Dub runs into VoxPocket's folder: VoxPocket
//! itself, Whisper and the speech separator. Each is pinned to a release and
//! checked against its SHA-256; a download cut short picks up where it was.

use std::fs;
use std::io::{Read as _, Write as _};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::EngineError;

/// What `ready` holds once everything of this version is installed. Bumped
/// whenever [`MODELS`] changes.
const SETUP_VERSION: &str = "3";

/// One model file.
pub struct Model {
    /// Its name in VoxPocket's folder.
    pub file: &'static str,
    pub what: &'static str,
    pub url: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
}

pub const MODELS: [Model; 3] = [
    Model {
        file: "voxpocket.gguf",
        what: "VoxPocket, the Khmer voice",
        url: "https://huggingface.co/kator-app/VoxPocket-Khmer-GGUF/resolve/\
              946842acf454d8b033f4b6a71e8f64a5c0252bc1/voxpocket-v6.3-Q8_0.gguf",
        bytes: 1_031_444_192,
        sha256: "8592cfd0cb43fdd4de38d3e48a6f2865018a74e2ec90f79e0e6083ef7a7bfb70",
    },
    Model {
        file: "whisper.bin",
        what: "Whisper, which hears the speech",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/\
              5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3-turbo-q5_0.bin",
        bytes: 574_041_195,
        sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
    },
    Model {
        file: "separator.onnx",
        what: "the separator, which takes the speech out of the music",
        url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/\
              source-separation-models/UVR-MDX-NET-Voc_FT.onnx",
        bytes: 66_762_795,
        sha256: "e411182ce2c53541fefdcc99a8f46f2fe03978eb22038b9497c1d9d95a00fad4",
    },
];

/// Everything downloaded, in bytes.
pub const INSTALL_BYTES: u64 = MODELS[0].bytes + MODELS[1].bytes + MODELS[2].bytes;

/// How far an install has got.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallProgress {
    /// What it's doing, such as "Downloading Whisper...".
    pub step: String,
    /// Downloaded so far, of [`INSTALL_BYTES`].
    pub bytes: u64,
}

impl InstallProgress {
    /// How far along it is, as a whole percentage. 100 only once it's done.
    pub fn percent(&self) -> u8 {
        (self.bytes.saturating_mul(100) / INSTALL_BYTES).min(99) as u8
    }
}

/// Whether every model of this version is in `home`.
pub fn installed(home: &Path) -> bool {
    fs::read_to_string(home.join("ready")).is_ok_and(|v| v.trim() == SETUP_VERSION)
}

/// Installs into `home`, picking up where an earlier try stopped. Blocks for
/// as long as the download takes, reporting about once a second.
pub fn install(home: &Path, progress: &mut dyn FnMut(InstallProgress)) -> Result<(), EngineError> {
    fs::create_dir_all(home).map_err(|e| disk(home, e))?;
    let agent = agent();
    let mut done = 0;
    for model in &MODELS {
        let path = home.join(model.file);
        if !(fs::metadata(&path).is_ok_and(|m| m.len() == model.bytes)) {
            let step = format!("Downloading {}...", model.what);
            download(&agent, model, &path, &mut |bytes| {
                progress(InstallProgress {
                    step: step.clone(),
                    bytes: done + bytes,
                })
            })?;
        }
        done += model.bytes;
    }
    // What the Python install left behind: about 6 GB the Dub no longer uses.
    for old in ["venv", "model", "whisper", "uv"] {
        let _ = fs::remove_dir_all(home.join(old));
    }
    let ready = home.join("ready");
    fs::write(&ready, format!("{SETUP_VERSION}\n")).map_err(|e| disk(&ready, e))
}

/// Downloads `model` to `path` through `<path>.part`, which is kept between
/// tries so the next one resumes it.
fn download(
    agent: &ureq::Agent,
    model: &Model,
    path: &Path,
    progress: &mut dyn FnMut(u64),
) -> Result<(), EngineError> {
    let part = path.with_extension("part");
    let have = fs::metadata(&part).map_or(0, |m| m.len()).min(model.bytes);
    let mut response = get(agent, model.url, have)?;
    // 206 picks up where it was; 200 is the whole file again.
    let resumed = response.status().as_u16() == 206;
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(resumed)
        .write(true)
        .truncate(!resumed)
        .open(&part)
        .map_err(|e| disk(&part, e))?;
    let mut got = if resumed { have } else { 0 };
    let mut reader = response.body_mut().as_reader();
    let mut buf = vec![0u8; 256 * 1024];
    let mut said = Instant::now();
    progress(got);
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| offline(format!("The download of {} was cut short: {e}", model.url)))?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n]).map_err(|e| disk(&part, e))?;
        got += n as u64;
        if said.elapsed() >= Duration::from_secs(1) {
            progress(got);
            said = Instant::now();
        }
    }
    file.sync_all().map_err(|e| disk(&part, e))?;
    drop(file);

    let sum = sha256(&part)?;
    if got != model.bytes || sum != model.sha256 {
        // Bad bytes can't be resumed from: start it over next time.
        let _ = fs::remove_file(&part);
        return Err(EngineError {
            cause: format!("The download of {} came out wrong. Try again.", model.what),
            details: format!(
                "{}: {got} bytes with SHA-256 {sum}, expected {} bytes with {}",
                model.url, model.bytes, model.sha256
            ),
        });
    }
    fs::rename(&part, path).map_err(|e| disk(path, e))
}

/// GETs `url` from byte `from`, following redirects by hand so the range is
/// asked of the CDN too.
fn get(
    agent: &ureq::Agent,
    url: &str,
    from: u64,
) -> Result<ureq::http::Response<ureq::Body>, EngineError> {
    let mut url = url.to_owned();
    for _ in 0..10 {
        let mut request = agent.get(&url);
        if from > 0 {
            request = request.header("Range", format!("bytes={from}-"));
        }
        let response = request.call().map_err(|e| offline(format!("{url}: {e}")))?;
        let status = response.status().as_u16();
        if (300..400).contains(&status) {
            let location = response
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default();
            url = if location.starts_with('/') {
                let origin = url.splitn(4, '/').take(3).collect::<Vec<_>>().join("/");
                format!("{origin}{location}")
            } else {
                location.to_owned()
            };
            continue;
        }
        if status == 200 || status == 206 {
            return Ok(response);
        }
        return Err(offline(format!("{url} answered HTTP {status}")));
    }
    Err(offline(format!("Too many redirects from {url}")))
}

fn agent() -> ureq::Agent {
    // ring, as GPUI, the fetcher and the publisher already use it.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let tls = ureq::tls::TlsConfig::builder()
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .unversioned_rustls_crypto_provider(provider)
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_body(None)
        .timeout_recv_response(Some(Duration::from_secs(60)))
        .user_agent("vidpipe")
        .build()
        .new_agent()
}

fn sha256(path: &Path) -> Result<String, EngineError> {
    let mut file = fs::File::open(path).map_err(|e| disk(path, e))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| disk(path, e))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

fn offline(details: String) -> EngineError {
    EngineError {
        cause: "The voice models couldn't be downloaded. Check the connection and try again: \
                it picks up where it stopped."
            .into(),
        details,
    }
}

fn disk(path: &Path, error: std::io::Error) -> EngineError {
    EngineError {
        cause: format!("Couldn't use {}.", path.display()),
        details: error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_only_when_this_version_finished() {
        let home = tempfile::tempdir().unwrap();
        assert!(!installed(home.path()));
        fs::write(home.path().join("ready"), "2\n").unwrap();
        assert!(!installed(home.path()));
        fs::write(home.path().join("ready"), "3\n").unwrap();
        assert!(installed(home.path()));
        let at = |bytes| {
            InstallProgress {
                step: String::new(),
                bytes,
            }
            .percent()
        };
        assert_eq!(
            (at(0), at(INSTALL_BYTES / 2), at(INSTALL_BYTES)),
            (0, 50, 99)
        );
    }
}
