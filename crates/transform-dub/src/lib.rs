//! The Dub Transform: the video's speech replaced with Khmer speech, over its
//! own music and effects.
//!
//! ```text
//! hear       separate the speech from the music, and write down each line
//!            with its timing (Whisper and a separator, Local Models)
//! translate  each line into Khmer that fits its moment (Claude Code)
//! speak      each line with VoxPocket, a man's or a woman's voice by pitch
//! fit        a line that still runs long is reworded shorter, never sped up,
//!            up to twice; then it spills into the silence after it
//! mix        the Khmer lines over the music, into a copy of the video
//! ```
//!
//! Its work is kept in VoxPocket's folder under `jobs/<video id>/`, so a Dub
//! stopped part-way picks up where it was, and only new lines are spoken.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};
use vidpipe_core::{Transform, TransformError, TransformInput, TransformOutput, TransformProgress};
use vidpipe_engine_claude::ClaudeCode;
use vidpipe_engine_voxpocket::{Folders, Progress, Script, SpokenLine, VoxPocket};

pub const DUB: &str = "Dub";

/// Khmer is spoken at about this many syllables a second.
const SYLLABLES_PER_SECOND: f64 = 5.0;
/// A line may run this much over its moment before it's reworded.
const TOLERANCE: f64 = 1.1;
const REWORDS: usize = 2;
/// At or above this pitch, in Hz, a line gets the woman's voice.
const WOMAN_PITCH: f64 = 165.0;
/// The gap kept between two lines that would overlap.
const GAP: f64 = 0.05;

const VOICES: [(&str, &str); 2] = [
    ("man", "A young man, warm and clear voice"),
    ("woman", "A young woman, warm and clear voice"),
];

const TRANSLATE_PROMPT: &str = "You translate the spoken lines of a short video into natural, \
    casual spoken Khmer for a Khmer dub. Each line has \"seconds\", the time it may take, and \
    \"syllables\", the most Khmer syllables that fit in it. Stay within the syllables: keep the \
    meaning and tone, drop filler. Write numbers as Khmer words. Reply with only a JSON array of \
    strings, one Khmer line per input line, in order.";

const REWORD_PROMPT: &str = "You shorten lines of a Khmer dub that take too long to say. Each \
    has \"khmer\", the line, and \"syllables\", the most it may have. Reword each to fit: keep \
    the meaning and tone, drop what matters least. Reply with only a JSON array of strings, one \
    per input line, in order.";

/// The Dub Transform.
pub struct Dub {
    claude: ClaudeCode,
    voice: VoxPocket,
    /// VoxPocket's folder, where `setup.sh` also puts the dub's hearing.
    home: PathBuf,
    ffmpeg: PathBuf,
}

impl Dub {
    pub fn new(claude: ClaudeCode, home: PathBuf, ffmpeg: PathBuf) -> Self {
        Self {
            claude,
            voice: VoxPocket::in_folder(&home),
            home,
            ffmpeg,
        }
    }

    fn hear(&self, job: &Path, video: &Path) -> Result<Heard, TransformError> {
        let heard = job.join("heard.json");
        if let Some(found) = read_json(&heard) {
            return Ok(found);
        }
        self.ffmpeg(
            Command::new(&self.ffmpeg)
                .args(["-loglevel", "error", "-y", "-i"])
                .arg(video)
                .args(["-vn", "-ac", "2", "-ar", "44100"])
                .arg(job.join("audio.wav")),
        )?;
        let output = Command::new(self.home.join("venv/bin/python"))
            .args(["-I", "-c", include_str!("hear.py")])
            .arg(job)
            .arg(&self.home)
            .env("HF_HUB_OFFLINE", "1")
            .output()
            .map_err(|e| not_set_up(e.to_string()))?;
        if !output.status.success() {
            #[derive(Deserialize)]
            struct Failed {
                kind: String,
                details: String,
            }
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(match serde_json::from_str::<Failed>(stdout.trim()) {
                Ok(f) if f.kind == "setup" => not_set_up(f.details),
                Ok(f) if f.kind == "memory" => TransformError::new(f.details)
                    .with_cause("The Mac ran out of memory. Close other apps and try again."),
                Ok(f) => TransformError::new(f.details)
                    .with_cause("Relay couldn't hear the video's speech."),
                Err(_) => TransformError::new(format!("{stdout}\n{stderr}"))
                    .with_cause("Relay couldn't hear the video's speech."),
            });
        }
        read_json(&heard).ok_or_else(|| {
            TransformError::new(format!("No {}", heard.display()))
                .with_cause("Relay couldn't hear the video's speech.")
        })
    }

    /// The Khmer lines, kept from the last run if the Instructions are the same.
    fn translate(
        &self,
        job: &Path,
        heard: &Heard,
        slots: &[f64],
        instructions: &str,
    ) -> Result<Vec<String>, TransformError> {
        let path = job.join("khmer.json");
        if let Some(kept) = read_json::<Translation>(&path)
            && kept.instructions == instructions
            && kept.lines.len() == heard.lines.len()
        {
            return Ok(kept.lines);
        }
        let asked: Vec<_> = heard
            .lines
            .iter()
            .zip(slots)
            .map(|(line, slot)| {
                serde_json::json!({
                    "text": line.text,
                    "seconds": (slot * 10.0).round() / 10.0,
                    "syllables": syllables(*slot),
                })
            })
            .collect();
        let system = with_instructions(TRANSLATE_PROMPT, instructions);
        let lines = self.ask_lines(&system, &serde_json::to_string(&asked).unwrap_or_default())?;
        if lines.len() != heard.lines.len() {
            return Err(TransformError::new(lines.join("\n")).with_cause(format!(
                "Claude Code translated {} lines instead of {}.",
                lines.len(),
                heard.lines.len()
            )));
        }
        write_json(
            &path,
            &Translation {
                instructions: instructions.to_owned(),
                lines: lines.clone(),
            },
        )?;
        Ok(lines)
    }

    fn ask_lines(&self, system: &str, input: &str) -> Result<Vec<String>, TransformError> {
        let reply = self.claude.ask(system, input)?;
        json_array(&reply).ok_or_else(|| {
            TransformError::new(reply).with_cause("Claude Code's translation couldn't be read.")
        })
    }

    fn speak(
        &self,
        job: &Path,
        heard: &Heard,
        khmer: &[String],
        progress: &mut dyn FnMut(TransformProgress),
        round: usize,
    ) -> Result<Vec<SpokenLine>, TransformError> {
        let script = Script::parse(&script(heard, khmer)).map_err(|e| {
            TransformError::new(e.to_string()).with_cause("A Khmer line can't be spoken.")
        })?;
        let folders = Folders {
            out: job.join("speech"),
            // Shared by every Job, so the Page's voices stay the same.
            voices: self.home.join("voices"),
        };
        let total = khmer.len().max(1);
        self.voice
            .speak(&script, &folders, &[], &mut |step| {
                if let Progress::Spoken { index, .. } = step {
                    // Speaking is most of the work: 20% to 90%, less for rewords.
                    let span = if round == 0 { 60 } else { 10 };
                    let base = 20 + if round == 0 { 0 } else { 60 + 5 * round };
                    progress(percent(base + span * (index + 1) / total));
                }
            })
            .map_err(|e| TransformError::new(e.details).with_cause(e.cause))
    }

    fn mix(
        &self,
        job: &Path,
        video: &Path,
        spoken: &[SpokenLine],
        starts: &[f64],
        out: &Path,
    ) -> Result<(), TransformError> {
        let mut command = Command::new(&self.ffmpeg);
        command
            .args(["-loglevel", "error", "-y", "-i"])
            .arg(video)
            .arg("-i")
            .arg(job.join("background.wav"));
        for line in spoken {
            command.arg("-i").arg(job.join("speech").join(&line.file));
        }
        command
            .args(["-filter_complex", &mix_filter(starts)])
            .args([
                "-map", "0:v", "-map", "[out]", "-c:v", "copy", "-c:a", "aac",
            ])
            .arg(out);
        self.ffmpeg(&mut command)
    }

    fn ffmpeg(&self, command: &mut Command) -> Result<(), TransformError> {
        let output = command.output().map_err(|e| {
            TransformError::new(format!("{}: {e}", self.ffmpeg.display()))
                .with_cause("ffmpeg isn't installed. Install it from Settings → Tools.")
        })?;
        if output.status.success() {
            Ok(())
        } else {
            Err(
                TransformError::new(String::from_utf8_lossy(&output.stderr).into_owned())
                    .with_cause("ffmpeg couldn't work with the video."),
            )
        }
    }
}

impl Transform for Dub {
    fn name(&self) -> &str {
        DUB
    }

    fn run(
        &mut self,
        input: &TransformInput,
        progress: &mut dyn FnMut(TransformProgress),
    ) -> Result<TransformOutput, TransformError> {
        let job = self.home.join("jobs").join(&input.video_id);
        std::fs::create_dir_all(&job).map_err(|e| disk(&job, e))?;
        progress(percent(0));
        let heard = self.hear(&job, &input.file)?;
        // Nothing to dub, or it's Khmer already.
        if heard.lines.is_empty() || heard.language == "km" {
            return Ok(TransformOutput::default());
        }
        progress(percent(15));
        let slots = slots(&heard.lines);
        let mut khmer = self.translate(&job, &heard, &slots, &input.instructions)?;
        progress(percent(20));

        let mut spoken = self.speak(&job, &heard, &khmer, progress, 0)?;
        for round in 1..=REWORDS {
            let seconds: Vec<f64> = spoken.iter().map(|l| l.seconds).collect();
            let long = too_long(&seconds, &slots);
            if long.is_empty() {
                break;
            }
            let asked: Vec<_> = long
                .iter()
                .map(|&i| {
                    serde_json::json!({
                        "khmer": khmer[i],
                        "syllables": shorter_syllables(&khmer[i], slots[i], seconds[i]),
                    })
                })
                .collect();
            let system = with_instructions(REWORD_PROMPT, &input.instructions);
            let shorter =
                self.ask_lines(&system, &serde_json::to_string(&asked).unwrap_or_default())?;
            for (&i, line) in long.iter().zip(shorter) {
                khmer[i] = line;
            }
            spoken = self.speak(&job, &heard, &khmer, progress, round)?;
        }
        progress(percent(95));

        let wanted: Vec<f64> = heard.lines.iter().map(|l| l.start).collect();
        let seconds: Vec<f64> = spoken.iter().map(|l| l.seconds).collect();
        let out = dubbed_name(&input.file);
        self.mix(&job, &input.file, &spoken, &place(&wanted, &seconds), &out)?;
        Ok(TransformOutput {
            file: Some(out),
            description: None,
        })
    }
}

/// What `hear.py` heard.
#[derive(Debug, Clone, PartialEq, Deserialize)]
struct Heard {
    language: String,
    lines: Vec<HeardLine>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct HeardLine {
    start: f64,
    end: f64,
    text: String,
    /// In Hz; 0 if unclear.
    pitch: f64,
}

#[derive(Serialize, Deserialize)]
struct Translation {
    instructions: String,
    lines: Vec<String>,
}

/// The time each line may take: until just before the next one starts, and
/// never less than the original took.
fn slots(lines: &[HeardLine]) -> Vec<f64> {
    lines
        .iter()
        .enumerate()
        .map(|(i, line)| {
            let next = lines.get(i + 1).map_or(line.end + 1.5, |n| n.start - 0.1);
            next.max(line.end) - line.start
        })
        .collect()
}

fn syllables(seconds: f64) -> usize {
    ((seconds * SYLLABLES_PER_SECOND).floor() as usize).max(1)
}

/// The lines that run longer than their moment allows.
fn too_long(seconds: &[f64], slots: &[f64]) -> Vec<usize> {
    (0..seconds.len())
        .filter(|&i| seconds[i] > slots[i] * TOLERANCE)
        .collect()
}

/// How many syllables a line should shrink to, scaled from how long it ran.
/// Khmer has about one syllable per three characters.
fn shorter_syllables(khmer: &str, slot: f64, took: f64) -> usize {
    let now = khmer.chars().count().div_ceil(3).max(1);
    ((now as f64 * slot / took).floor() as usize).clamp(1, now)
}

/// Where each line starts: when it was said, or after the line before ends.
fn place(wanted: &[f64], seconds: &[f64]) -> Vec<f64> {
    let mut free = 0.0_f64;
    wanted
        .iter()
        .zip(seconds)
        .map(|(&want, &took)| {
            let at = want.max(free);
            free = at + took + GAP;
            at
        })
        .collect()
}

fn voice(pitch: f64) -> &'static str {
    if pitch >= WOMAN_PITCH {
        VOICES[1].0
    } else {
        VOICES[0].0
    }
}

/// The lines as a VoxPocket script.
fn script(heard: &Heard, khmer: &[String]) -> String {
    let mut script: String = VOICES
        .iter()
        .map(|(name, voice)| format!("@{name} = {voice}\n"))
        .collect();
    for (line, text) in heard.lines.iter().zip(khmer) {
        // A script line is one line, and can't start with a style's bracket.
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let text = text.trim_start_matches(['(', ')', ' ']);
        let text = if text.is_empty() { "…" } else { text };
        script.push_str(&format!("{}: {text}\n", voice(line.pitch)));
    }
    script
}

/// Mixes input 1 (the background) with inputs 2.. (the lines), each delayed
/// to its start, keeping the background's length.
fn mix_filter(starts: &[f64]) -> String {
    let mut filter = String::new();
    let mut labels = String::from("[1:a]");
    for (i, start) in starts.iter().enumerate() {
        let ms = (start * 1000.0).round() as u64;
        filter.push_str(&format!("[{}:a]adelay={ms}:all=1[l{i}];", i + 2));
        labels.push_str(&format!("[l{i}]"));
    }
    filter.push_str(&format!(
        "{labels}amix=inputs={}:normalize=0:duration=first[out]",
        starts.len() + 1
    ));
    filter
}

/// `clip.mp4` → `clip.km.mp4`, beside it.
fn dubbed_name(video: &Path) -> PathBuf {
    let stem = video.file_stem().unwrap_or_default().to_string_lossy();
    video.with_file_name(format!("{stem}.km.mp4"))
}

fn percent(value: usize) -> TransformProgress {
    TransformProgress {
        percent: Some(value.min(100) as u8),
    }
}

/// The JSON array of strings in `reply`, which may have words around it.
fn json_array(reply: &str) -> Option<Vec<String>> {
    let (start, end) = (reply.find('[')?, reply.rfind(']')?);
    serde_json::from_str(reply.get(start..=end)?).ok()
}

fn with_instructions(base: &str, instructions: &str) -> String {
    match instructions.trim() {
        "" => base.to_owned(),
        extra => format!("{base}\n\nThe Page owner's instructions, which come first: {extra}"),
    }
}

fn not_set_up(details: String) -> TransformError {
    TransformError::new(details)
        .with_cause("The Dub isn't set up. Install the voice models in Settings → Tools.")
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Option<T> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<(), TransformError> {
    let json = serde_json::to_vec_pretty(value).unwrap_or_default();
    std::fs::write(path, json).map_err(|e| disk(path, e))
}

fn disk(path: &Path, error: std::io::Error) -> TransformError {
    TransformError::new(error.to_string()).with_cause(format!("Couldn't use {}.", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(start: f64, end: f64, pitch: f64) -> HeardLine {
        HeardLine {
            start,
            end,
            text: "words".into(),
            pitch,
        }
    }

    #[test]
    fn a_line_may_run_until_just_before_the_next() {
        let lines = [
            line(1.0, 2.0, 0.0),
            line(4.0, 4.5, 0.0),
            line(4.6, 5.0, 0.0),
        ];
        let slots = slots(&lines);
        assert!((slots[0] - 2.9).abs() < 1e-9);
        // The next starts too soon: the line keeps its own length.
        assert!((slots[1] - 0.5).abs() < 1e-9);
        // The last gets a little after it.
        assert!((slots[2] - 1.9).abs() < 1e-9);
    }

    #[test]
    fn only_lines_more_than_ten_percent_over_are_reworded() {
        assert_eq!(too_long(&[2.0, 2.3, 1.0], &[2.0, 2.0, 2.0]), vec![1]);
        assert_eq!(shorter_syllables(&"ក".repeat(30), 2.0, 4.0), 5);
        assert_eq!(syllables(2.0), 10);
    }

    #[test]
    fn a_line_that_runs_long_pushes_the_next_later() {
        let starts = place(&[0.0, 1.0, 5.0], &[2.0, 1.0, 1.0]);
        assert_eq!(starts, vec![0.0, 2.05, 5.0]);
    }

    #[test]
    fn the_voice_follows_the_pitch() {
        assert_eq!(voice(120.0), "man");
        assert_eq!(voice(0.0), "man");
        assert_eq!(voice(210.0), "woman");
    }

    #[test]
    fn the_script_parses_and_keeps_line_order() {
        let heard = Heard {
            language: "ja".into(),
            lines: vec![line(0.0, 1.0, 100.0), line(1.0, 2.0, 220.0)],
        };
        let source = script(&heard, &["(សួស្តី\nបង".into(), "  ".into()]);
        let script = Script::parse(&source).unwrap();
        let lines = script.lines();
        assert_eq!(
            (lines[0].character.as_str(), lines[0].text.as_str()),
            ("man", "សួស្តី បង")
        );
        assert_eq!(lines[1].character, "woman");
    }

    #[test]
    fn lines_are_mixed_at_their_starts_over_the_background() {
        assert_eq!(
            mix_filter(&[0.5, 2.0]),
            "[2:a]adelay=500:all=1[l0];[3:a]adelay=2000:all=1[l1];\
             [1:a][l0][l1]amix=inputs=3:normalize=0:duration=first[out]"
        );
    }

    #[test]
    fn claude_replies_are_read_with_words_around_them() {
        assert_eq!(
            json_array("Here:\n[\"ក\", \"ខ\"]\nDone."),
            Some(vec!["ក".into(), "ខ".into()])
        );
        assert_eq!(json_array("no list"), None);
        assert_eq!(
            dubbed_name(Path::new("/l/abc.mp4")),
            PathBuf::from("/l/abc.km.mp4")
        );
    }
}
