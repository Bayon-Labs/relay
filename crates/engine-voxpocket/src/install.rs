//! Installs VoxPocket and the dub's hearing from Relay, by running `setup.sh`.

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use crate::EngineError;

/// What `setup.sh` writes to `ready` when it finishes. Bumped with it.
const SETUP_VERSION: &str = "2";

/// How far an install has got.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallProgress {
    /// What it's doing, such as "Downloading VoxPocket (3.6 GB)...".
    pub step: String,
    /// The size of the install folder so far.
    pub bytes: u64,
}

/// Whether everything `setup.sh` installs into `home` is there.
pub fn installed(home: &Path) -> bool {
    std::fs::read_to_string(home.join("ready")).is_ok_and(|v| v.trim() == SETUP_VERSION)
}

/// Installs into `home`, picking up where an earlier try stopped. Blocks for
/// as long as the download takes, reporting every few seconds.
pub fn install(home: &Path, progress: &mut dyn FnMut(InstallProgress)) -> Result<(), EngineError> {
    // An app opened from the Dock doesn't get the shell's PATH.
    let path = std::env::var("PATH").unwrap_or_default();
    let user = dirs::home_dir().unwrap_or_default();
    let path = format!(
        "{}:{}:/opt/homebrew/bin:/usr/local/bin:{path}",
        user.join(".local/bin").display(),
        user.join(".cargo/bin").display(),
    );
    let mut child = Command::new("/bin/sh")
        .args(["-c", include_str!("../setup.sh")])
        .env("VIDPIPE_VOXPOCKET", home)
        .env("PATH", path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| failed(e.to_string()))?;
    let stdout = child.stdout.take().expect("stdout is piped");
    let stderr = child.stderr.take().expect("stderr is piped");
    let errors = std::thread::spawn(move || {
        let mut lines: Vec<String> = BufReader::new(stderr)
            .lines()
            .map_while(Result::ok)
            .collect();
        lines.drain(..lines.len().saturating_sub(40));
        lines.join("\n")
    });
    let (send, steps) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if send.send(line).is_err() {
                break;
            }
        }
    });

    let mut step = "Starting...".to_owned();
    loop {
        match steps.recv_timeout(Duration::from_secs(2)) {
            Ok(line) => step = line,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        progress(InstallProgress {
            step: step.clone(),
            bytes: size(home),
        });
    }
    let status = child.wait().map_err(|e| failed(e.to_string()))?;
    let details = errors.join().unwrap_or_default();
    if status.success() && installed(home) {
        return Ok(());
    }
    let last = details.lines().last().unwrap_or_default();
    Err(EngineError {
        cause: if last.starts_with("VoxPocket needs Python") {
            last.to_owned()
        } else {
            "The voice models couldn't be installed. Check the connection and try again: \
             it picks up where it stopped."
                .to_owned()
        },
        details,
    })
}

fn failed(details: String) -> EngineError {
    EngineError {
        cause: "The voice models' installer couldn't start.".into(),
        details,
    }
}

/// The size of everything under `folder`, not following links.
fn size(folder: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| match entry.file_type() {
            Ok(kind) if kind.is_dir() => size(&entry.path()),
            Ok(kind) if kind.is_file() => entry.metadata().map_or(0, |m| m.len()),
            _ => 0,
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_only_when_setup_finished_this_version() {
        let home = tempfile::tempdir().unwrap();
        assert!(!installed(home.path()));
        std::fs::write(home.path().join("ready"), "1\n").unwrap();
        assert!(!installed(home.path()));
        std::fs::write(home.path().join("ready"), "2\n").unwrap();
        assert!(installed(home.path()));
        assert!(size(home.path()) > 0);
    }
}
