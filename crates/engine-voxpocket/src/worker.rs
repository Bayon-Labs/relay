//! The background process that holds the model: `voxpocket-worker`.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::{EngineError, VoxPocket, not_set_up};

/// How much of the worker's stderr is kept for "Show details".
const STDERR_LINES: usize = 60;

/// One thing to speak.
#[derive(Serialize)]
pub(crate) struct Job<'a> {
    pub text: &'a str,
    /// Whose voice it is, if `clip` is only for the way it's said.
    pub voice: Option<&'a Path>,
    /// What the speech carries on from, in the same voice and mood, and what's
    /// said in it; without them, `text` starts with the voice's description.
    pub clip: Option<&'a Path>,
    pub transcript: Option<&'a str>,
    pub audio: &'a Path,
}

#[derive(Deserialize)]
#[serde(tag = "event", rename_all = "lowercase")]
enum Answer {
    Ready,
    Spoken,
    Failed { kind: String, details: String },
}

/// A running worker with its model loaded. Dropping it stops the process.
pub(crate) struct Worker {
    child: Child,
    stdin: ChildStdin,
    answers: Receiver<String>,
    stderr: Option<JoinHandle<String>>,
    timeout: Duration,
    stop: Arc<AtomicBool>,
}

impl Worker {
    pub fn start(engine: &VoxPocket) -> Result<Self, EngineError> {
        if !engine.model.is_file() {
            return Err(not_set_up(format!(
                "No model at {}",
                engine.model.display()
            )));
        }
        let mut child = Command::new(&engine.worker)
            .arg(&engine.model)
            // Else macOS keeps big blocks it's done with: 0.5 GB of them.
            .env("MallocLargeCache", "0")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| not_set_up(format!("{}: {e}", engine.worker.display())))?;
        let stdin = child.stdin.take().expect("stdin is piped");
        let stdout = child.stdout.take().expect("stdout is piped");
        let stderr = child.stderr.take().expect("stderr is piped");
        let (send, answers) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if send.send(line).is_err() {
                    break;
                }
            }
        });
        let mut worker = Self {
            child,
            stdin,
            answers,
            stderr: Some(std::thread::spawn(move || last_lines(stderr))),
            timeout: engine.timeout,
            stop: engine.stop.clone(),
        };
        worker.wait()?;
        Ok(worker)
    }

    /// Speaks one job. Blocks until its file is written.
    pub fn speak(&mut self, job: &Job) -> Result<(), EngineError> {
        let mut line = serde_json::to_string(job).map_err(|e| EngineError {
            cause: "A file's name can't be passed to VoxPocket.".into(),
            details: e.to_string(),
        })?;
        line.push('\n');
        // If the worker has died, `wait` finds out and says why.
        let _ = self.stdin.write_all(line.as_bytes());
        self.wait()
    }

    fn wait(&mut self) -> Result<(), EngineError> {
        let deadline = Instant::now() + self.timeout;
        let answer = loop {
            let answer = self.answers.recv_timeout(Duration::from_millis(100));
            if self.stop.load(Ordering::Relaxed) {
                return Err(EngineError {
                    cause: "Cancelled.".into(),
                    details: self.stop(),
                });
            }
            if answer != Err(RecvTimeoutError::Timeout) || Instant::now() >= deadline {
                break answer;
            }
        };
        let line = match answer {
            Ok(line) => line,
            Err(RecvTimeoutError::Timeout) => {
                return Err(EngineError {
                    cause: format!(
                        "VoxPocket gave no answer for {} minutes, so it was stopped.",
                        self.timeout.as_secs().div_ceil(60)
                    ),
                    details: self.stop(),
                });
            }
            Err(RecvTimeoutError::Disconnected) => {
                let details = self.stop();
                // macOS kills with signal 9 when memory runs out. Anything
                // else is a crash, which closing apps won't help.
                let cause = if details.starts_with("signal: 9") {
                    "VoxPocket was stopped by macOS. The Mac may have run out of memory: \
                     close other apps and try again."
                } else {
                    "VoxPocket stopped unexpectedly. Try again."
                };
                return Err(EngineError {
                    cause: cause.into(),
                    details,
                });
            }
        };
        match serde_json::from_str(&line) {
            Ok(Answer::Ready | Answer::Spoken) => Ok(()),
            Ok(Answer::Failed { kind, details }) => Err(match kind.as_str() {
                "setup" => not_set_up(details),
                "memory" => EngineError {
                    cause: "The Mac ran out of memory. Close other apps and try again.".into(),
                    details,
                },
                _ => EngineError {
                    cause: "VoxPocket couldn't speak this line.".into(),
                    details,
                },
            }),
            Err(e) => Err(EngineError {
                cause: "VoxPocket gave an answer Relay can't read.".into(),
                details: format!("{e}: {line}"),
            }),
        }
    }

    /// Stops the process and returns what it last printed to stderr.
    fn stop(&mut self) -> String {
        let _ = self.child.kill();
        let status = self.child.wait();
        let stderr = self.stderr.take().and_then(|t| t.join().ok());
        let status = status.map_or_else(|e| e.to_string(), |s| s.to_string());
        format!("{status}\n{}", stderr.unwrap_or_default())
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn last_lines(pipe: impl Read) -> String {
    let mut lines = VecDeque::new();
    let mut pipe = BufReader::new(pipe);
    let mut line = Vec::new();
    while pipe.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
        if lines.len() == STDERR_LINES {
            lines.pop_front();
        }
        lines.push_back(String::from_utf8_lossy(&line).into_owned());
        line.clear();
    }
    lines.into_iter().collect()
}
