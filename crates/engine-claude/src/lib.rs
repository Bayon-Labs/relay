//! Claude Code as a CLI Agent Engine: runs `claude -p` in the background for
//! the Translate and Hashtags Transforms, and reads the Owner's Claude usage
//! limits (the 5-hour and weekly windows) from what every call reports.
//!
//! The contract is Claude Code's `--output-format stream-json` output: the
//! `result` line carries the answer, the `rate_limit_event` line the limits.
//! Checking the limits on demand runs `/usage` instead, which is free, and
//! reads its two limit lines. Neither is documented; if either changes, the
//! limits read as unknown and the Transforms keep working.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use serde::Deserialize;
use vidpipe_core::{
    Stop, Transform, TransformError, TransformInput, TransformOutput, TransformProgress,
};

/// How long one call may take before it's stopped.
const TIMEOUT: Duration = Duration::from_secs(120);
/// A fast model is plenty for a Description.
const MODEL: &str = "sonnet";

/// The Owner's Claude usage limits, as of the last call.
#[derive(Debug, Clone, PartialEq)]
pub struct Limits {
    pub five_hour: Window,
    pub seven_day: Window,
    pub checked_at: SystemTime,
}

/// One usage window.
#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    /// How much of the window is used, 0 to 100.
    pub used_percent: f64,
    pub resets: Resets,
}

/// When a usage window resets.
#[derive(Debug, Clone, PartialEq)]
pub enum Resets {
    At(SystemTime),
    /// As `/usage` words it, such as "Dec 22 at 12am".
    Text(String),
}

/// Why a call failed: a plain-language cause for the Owner, and the raw
/// error for "Show details".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineError {
    pub cause: String,
    pub details: String,
}

impl From<EngineError> for TransformError {
    fn from(e: EngineError) -> Self {
        TransformError::new(e.details).with_cause(e.cause)
    }
}

/// Runs Claude Code. Clones share the last known [`Limits`].
#[derive(Debug, Clone)]
pub struct ClaudeCode {
    program: PathBuf,
    model: &'static str,
    timeout: Duration,
    stop: Stop,
    limits: Arc<Mutex<Option<Limits>>>,
}

impl Default for ClaudeCode {
    fn default() -> Self {
        Self::new(find_claude())
    }
}

impl ClaudeCode {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            model: MODEL,
            timeout: TIMEOUT,
            stop: Stop::default(),
            limits: Arc::default(),
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Uses `model`, such as "opus", or [`MODEL`] when that one is busy or
    /// the Owner's plan doesn't have it.
    pub fn with_model(mut self, model: &'static str) -> Self {
        self.model = model;
        self
    }

    /// Gives up on a call once `stop` turns true.
    pub fn with_stop(mut self, stop: &Stop) -> Self {
        self.stop = stop.clone();
        self
    }

    /// The limits the last call reported, if any did.
    pub fn limits(&self) -> Option<Limits> {
        self.limits
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Makes the smallest call there is, to read the limits now. It uses a
    /// sliver of the 5-hour window itself.
    /// Rewrites `text` following the Owner's `instruction`, such as "make it
    /// shorter". Returns the whole new text.
    pub fn rewrite(&self, text: &str, instruction: &str) -> Result<String, EngineError> {
        let system = format!(
            "{REWRITE_PROMPT}\n\nThe owner's instruction: {}",
            instruction.trim()
        );
        self.ask(&system, text)
    }

    /// Which Claude account Claude Code is logged in to.
    pub fn account(&self) -> Result<Account, EngineError> {
        let failed = |details: String| EngineError {
            cause: "Couldn't tell which Claude account Claude Code uses.".into(),
            details,
        };
        let output = Command::new(&self.program)
            .args(["auth", "status"])
            .output()
            .map_err(|e| failed(format!("{}: {e}", self.program.display())))?;
        let text = String::from_utf8_lossy(&output.stdout);
        parse_account(&text).ok_or_else(|| failed(text.into_owned()))
    }

    /// Reads the limits now with Claude Code's `/usage`, which makes no
    /// model call and costs nothing.
    pub fn check_limits(&self) -> Result<Limits, EngineError> {
        let text = self.ask("", "/usage")?;
        let limits = parse_usage(&text).ok_or_else(|| EngineError {
            cause: "Claude Code's usage report has changed, so Relay can't read it.".into(),
            details: text,
        })?;
        *self.limits.lock().unwrap_or_else(|e| e.into_inner()) = Some(limits.clone());
        Ok(limits)
    }

    /// Asks Claude, with no tools, `system` as its instructions and `input`
    /// as the message. Returns the reply, trimmed.
    pub fn ask(&self, system: &str, input: &str) -> Result<String, EngineError> {
        self.ask_showing(system, input, &[])
    }

    /// As [`Self::ask`], with `pictures` after the message: what each one is,
    /// and a JPEG.
    pub fn ask_showing(
        &self,
        system: &str,
        input: &str,
        pictures: &[(String, Vec<u8>)],
    ) -> Result<String, EngineError> {
        let output = self.run(system, input, pictures)?;
        let parsed = parse_stream(&output.stdout);
        if let Some(limits) = parsed.limits.clone() {
            *self.limits.lock().unwrap_or_else(|e| e.into_inner()) = Some(limits);
        }
        let details = || {
            format!(
                "claude exited with {}\n{}\n{}",
                output.status, output.stdout, output.stderr
            )
        };
        match parsed.result {
            Some(Answer {
                text,
                is_error: false,
            }) if !text.trim().is_empty() => Ok(text.trim().to_owned()),
            Some(Answer {
                text,
                is_error: true,
            }) => Err(EngineError {
                cause: error_cause(&text, parsed.limits.as_ref()),
                details: details(),
            }),
            _ => Err(EngineError {
                cause: if output.stderr.to_lowercase().contains("login") {
                    NOT_LOGGED_IN.into()
                } else {
                    "Claude Code finished without an answer.".into()
                },
                details: details(),
            }),
        }
    }

    fn run(
        &self,
        system: &str,
        input: &str,
        pictures: &[(String, Vec<u8>)],
    ) -> Result<Output, EngineError> {
        let mut command = Command::new(&self.program);
        let mut input = input.to_owned();
        if !pictures.is_empty() {
            command.args(["--input-format", "stream-json"]);
            input = message_showing(&input, pictures);
        }
        if self.model != MODEL {
            command.args(["--fallback-model", MODEL]);
        }
        let mut child = command
            .args(["-p", "--output-format", "stream-json", "--verbose"])
            // Nothing but the prompt: no tools, settings, hooks, MCP servers
            // or saved session.
            .args(["--tools", "", "--setting-sources", ""])
            .args(["--strict-mcp-config", "--no-session-persistence"])
            .args(["--model", self.model, "--system-prompt", system])
            // Away from any project, so no CLAUDE.md is picked up.
            .current_dir(std::env::temp_dir())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| EngineError {
                cause: if e.kind() == std::io::ErrorKind::NotFound {
                    "Claude Code isn't installed. Install it from claude.com/code, log in, then Retry."
                        .into()
                } else {
                    "Claude Code couldn't be started.".into()
                },
                details: format!("{}: {e}", self.program.display()),
            })?;
        if let Some(mut stdin) = child.stdin.take() {
            // On its own thread, as pictures fill the pipe until they're read.
            // A closed pipe shows up as a failed call below.
            std::thread::spawn(move || stdin.write_all(input.as_bytes()));
        }
        let stdout = drain(child.stdout.take());
        let stderr = drain(child.stderr.take());
        let deadline = Instant::now() + self.timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() >= deadline => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(EngineError {
                        cause: format!(
                            "Claude Code took longer than {} seconds.",
                            self.timeout.as_secs()
                        ),
                        details: "timed out".into(),
                    });
                }
                Ok(None) if self.stop.load(Ordering::Relaxed) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(EngineError {
                        cause: "Cancelled.".into(),
                        details: "cancelled".into(),
                    });
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                Err(e) => {
                    return Err(EngineError {
                        cause: "Claude Code couldn't be started.".into(),
                        details: e.to_string(),
                    });
                }
            }
        };
        Ok(Output {
            status: status.to_string(),
            stdout: stdout.join().unwrap_or_default(),
            stderr: stderr.join().unwrap_or_default(),
        })
    }
}

/// One line of `--input-format stream-json`: `text`, then each picture under
/// what it is.
fn message_showing(text: &str, pictures: &[(String, Vec<u8>)]) -> String {
    let mut content = vec![serde_json::json!({"type": "text", "text": text})];
    for (what, jpeg) in pictures {
        let data = base64::engine::general_purpose::STANDARD.encode(jpeg);
        content.push(serde_json::json!({"type": "text", "text": what}));
        content.push(serde_json::json!({
            "type": "image",
            "source": {"type": "base64", "media_type": "image/jpeg", "data": data},
        }));
    }
    let message = serde_json::json!({
        "type": "user", "message": {"role": "user", "content": content},
    });
    format!("{message}\n")
}

const NOT_LOGGED_IN: &str =
    "Claude Code isn't logged in. Run `claude` in Terminal and log in, then Retry.";

fn error_cause(text: &str, limits: Option<&Limits>) -> String {
    let lower = text.to_lowercase();
    if lower.contains("login") || lower.contains("log in") || lower.contains("api key") {
        return NOT_LOGGED_IN.into();
    }
    let full = limits.and_then(|l| {
        [&l.five_hour, &l.seven_day]
            .into_iter()
            .find(|w| w.used_percent >= 100.0)
    });
    if full.is_some() || lower.contains("limit") {
        return "Your Claude usage limit is reached. Retry once it resets (see Settings → Claude)."
            .into();
    }
    format!("Claude Code returned an error: {}", text.trim())
}

struct Output {
    status: String,
    stdout: String,
    stderr: String,
}

fn drain(pipe: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_string(&mut text);
        }
        text
    })
}

/// Where Claude Code is. An app opened from Finder doesn't get the shell's
/// PATH, so the usual install locations are tried first.
pub fn find_claude() -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    let mut candidates = vec![
        home.join(".local/bin/claude"),
        home.join(".claude/local/claude"),
        PathBuf::from("/opt/homebrew/bin/claude"),
        PathBuf::from("/usr/local/bin/claude"),
    ];
    if let Some(path) = std::env::var_os("PATH") {
        candidates.extend(std::env::split_paths(&path).map(|d| d.join("claude")));
    }
    candidates
        .into_iter()
        .find(|p| is_file(p))
        .unwrap_or_else(|| PathBuf::from("claude"))
}

fn is_file(path: &Path) -> bool {
    path.metadata().is_ok_and(|m| m.is_file())
}

struct Answer {
    text: String,
    is_error: bool,
}

struct Parsed {
    result: Option<Answer>,
    limits: Option<Limits>,
}

#[derive(Deserialize)]
struct Line {
    #[serde(rename = "type")]
    kind: String,
    result: Option<String>,
    is_error: Option<bool>,
    rate_limit_info: Option<RateLimitInfo>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RateLimitInfo {
    unified_windows: Option<UnifiedWindows>,
}

#[derive(Deserialize)]
struct UnifiedWindows {
    five_hour: Option<RawWindow>,
    seven_day: Option<RawWindow>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawWindow {
    utilization: f64,
    resets_at: u64,
}

impl RawWindow {
    fn window(&self) -> Window {
        Window {
            used_percent: used_percent(self.utilization),
            resets: Resets::At(UNIX_EPOCH + Duration::from_secs(self.resets_at)),
        }
    }
}

/// The event's `utilization` is a fraction of the window, 0 to 1.
fn used_percent(utilization: f64) -> f64 {
    (utilization * 100.0).clamp(0.0, 100.0)
}

fn parse_stream(stdout: &str) -> Parsed {
    let mut parsed = Parsed {
        result: None,
        limits: None,
    };
    for line in stdout.lines() {
        let Ok(line) = serde_json::from_str::<Line>(line) else {
            continue;
        };
        match line.kind.as_str() {
            "result" => {
                parsed.result = Some(Answer {
                    text: line.result.unwrap_or_default(),
                    is_error: line.is_error.unwrap_or(false),
                });
            }
            "rate_limit_event" => {
                let windows = line.rate_limit_info.and_then(|i| i.unified_windows);
                if let Some(UnifiedWindows {
                    five_hour: Some(five),
                    seven_day: Some(seven),
                }) = windows
                {
                    parsed.limits = Some(Limits {
                        five_hour: five.window(),
                        seven_day: seven.window(),
                        checked_at: SystemTime::now(),
                    });
                }
            }
            _ => {}
        }
    }
    parsed
}

/// Reads the 5-hour and weekly lines of `/usage`'s report:
///
/// ```text
/// Current session: 62% used · 4h 32m of 5h · resets Dec 22 at 12am (Asia/Phnom_Penh)
/// Current week (all models): 45% used · day 3 of 7 · resets Dec 26 at 9pm (Asia/Phnom_Penh)
/// ```
fn parse_usage(text: &str) -> Option<Limits> {
    let window = |prefix: &str| {
        let line = text.lines().find(|l| l.trim_start().starts_with(prefix))?;
        let (_, rest) = line.split_once(':')?;
        let (percent, _) = rest.split_once("% used")?;
        let used_percent: f64 = percent.trim().parse().ok()?;
        let resets = line
            .split_once("resets ")
            .map(|(_, r)| r.split(" (").next().unwrap_or(r).trim().to_owned())
            .unwrap_or_default();
        Some(Window {
            used_percent: used_percent.clamp(0.0, 100.0),
            resets: Resets::Text(resets),
        })
    };
    Some(Limits {
        five_hour: window("Current session")?,
        seven_day: window("Current week")?,
        checked_at: SystemTime::now(),
    })
}

/// The Claude account Claude Code is logged in to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub logged_in: bool,
    /// The plan, such as "pro", "max" or "team"; empty if unknown.
    pub plan: String,
    /// The organization's name, if any.
    pub organization: Option<String>,
}

impl Account {
    /// How the account reads to the Owner, such as "Team · Acme".
    pub fn label(&self) -> String {
        if !self.logged_in {
            return "Not logged in".into();
        }
        let mut plan = self.plan.clone();
        if let Some(first) = plan.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        match (&plan[..], &self.organization) {
            ("", None) => "Logged in".into(),
            ("", Some(org)) => org.clone(),
            (plan, None) => plan.to_owned(),
            (plan, Some(org)) => format!("{plan} · {org}"),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AuthStatus {
    logged_in: bool,
    subscription_type: Option<String>,
    org_name: Option<String>,
}

fn parse_account(json: &str) -> Option<Account> {
    let status: AuthStatus = serde_json::from_str(json).ok()?;
    Some(Account {
        logged_in: status.logged_in,
        plan: status.subscription_type.unwrap_or_default(),
        organization: status.org_name.filter(|o| !o.is_empty()),
    })
}

/// `base`, plus the Owner's Instructions when there are any.
fn with_instructions(base: &str, instructions: &str) -> String {
    match instructions.trim() {
        "" => base.to_owned(),
        extra => format!("{base}\n\nThe Page owner's instructions, which come first: {extra}"),
    }
}

const REWRITE_PROMPT: &str = "You edit the text of a short video posted to a Cambodian \
    Facebook Page. Apply the owner's instruction to the text you're given, and keep everything \
    else as it is. Reply with the whole new text only: no notes, no quotes.";

/// The Translate Transform: the Description into Khmer, without the source
/// video's own hashtags.
pub struct Translate(pub ClaudeCode);

pub const TRANSLATE: &str = "Translate";
pub const HASHTAGS: &str = "Hashtags";

const TRANSLATE_PROMPT: &str = "You translate the text of short social videos into natural, \
    casual Khmer for a Cambodian Facebook audience. Remove every hashtag. Keep emoji and line \
    breaks. Reply with the Khmer text only: no notes, no quotes, no original.";

const HASHTAGS_PROMPT: &str = "You suggest hashtags for a short video posted to a Cambodian \
    Facebook Page. Given its text, reply with exactly 5 hashtags, a mix of Khmer and English, \
    separated by single spaces, on one line. Nothing else.";

impl Transform for Translate {
    fn name(&self) -> &str {
        TRANSLATE
    }

    fn run(
        &mut self,
        input: &TransformInput,
        stop: &Stop,
        _progress: &mut dyn FnMut(TransformProgress),
    ) -> Result<TransformOutput, TransformError> {
        if input.description.trim().is_empty() {
            return Ok(TransformOutput::default());
        }
        let khmer = self.0.clone().with_stop(stop).ask(
            &with_instructions(TRANSLATE_PROMPT, &input.instructions),
            &input.description,
        )?;
        Ok(TransformOutput {
            file: None,
            description: Some(khmer),
        })
    }
}

/// The Hashtags Transform: about 5 Khmer and English hashtags on a new line
/// at the end of the Description.
pub struct Hashtags(pub ClaudeCode);

impl Transform for Hashtags {
    fn name(&self) -> &str {
        HASHTAGS
    }

    fn run(
        &mut self,
        input: &TransformInput,
        stop: &Stop,
        _progress: &mut dyn FnMut(TransformProgress),
    ) -> Result<TransformOutput, TransformError> {
        let reply = self.0.clone().with_stop(stop).ask(
            &with_instructions(HASHTAGS_PROMPT, &input.instructions),
            &input.description,
        )?;
        let tags = hashtags(&reply);
        if tags.is_empty() {
            return Err(
                TransformError::new(reply).with_cause("Claude Code didn't suggest any hashtags.")
            );
        }
        let text = input.description.trim_end();
        let description = if text.is_empty() {
            tags
        } else {
            format!("{text}\n\n{tags}")
        };
        Ok(TransformOutput {
            file: None,
            description: Some(description),
        })
    }
}

/// The hashtags in `reply`, at most 5, space-separated.
fn hashtags(reply: &str) -> String {
    reply
        .split_whitespace()
        .map(|w| w.trim_end_matches([',', '.', ';', '、', '，']))
        .filter(|w| w.starts_with('#') && w.chars().count() > 1)
        .take(5)
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_usage_report_is_read() {
        let text = "You are currently using your subscription\n\n\
            Current session: 62% used · 4h 32m of 5h · resets Dec 22 at 12am (Asia/Phnom_Penh)\n\
            Current week (all models): 45% used · day 3 of 7 · resets Dec 26 at 9pm (Asia/Phnom_Penh)\n\
            \nLast 24h · 352 requests · 3 sessions\n  80%  Start fresh";
        let limits = parse_usage(text).unwrap();
        assert_eq!(limits.five_hour.used_percent, 62.0);
        assert_eq!(
            limits.five_hour.resets,
            Resets::Text("Dec 22 at 12am".into())
        );
        assert_eq!(limits.seven_day.used_percent, 45.0);
        assert_eq!(
            limits.seven_day.resets,
            Resets::Text("Dec 26 at 9pm".into())
        );
        assert_eq!(parse_usage("Something else entirely"), None);
    }

    #[test]
    fn the_account_reads_as_plan_and_organization() {
        let json = r#"{"loggedIn":true,"subscriptionType":"team","orgName":"Web Essentials"}"#;
        assert_eq!(
            parse_account(json).unwrap().label(),
            "Team · Web Essentials"
        );
        let json = r#"{"loggedIn":true,"subscriptionType":"pro"}"#;
        assert_eq!(parse_account(json).unwrap().label(), "Pro");
        let json = r#"{"loggedIn":false}"#;
        assert_eq!(parse_account(json).unwrap().label(), "Not logged in");
    }

    #[test]
    fn instructions_are_added_to_the_prompt() {
        assert_eq!(with_instructions("Base.", "  "), "Base.");
        assert!(with_instructions("Base.", "No emoji").ends_with("which come first: No emoji"));
    }

    #[test]
    fn only_hashtags_are_kept_and_at_most_five() {
        assert_eq!(
            hashtags("Here: #a #b, words #c #d #e #f #"),
            "#a #b #c #d #e"
        );
        assert_eq!(hashtags("none here"), "");
    }
}
