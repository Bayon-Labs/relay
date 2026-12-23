//! The Dub Transform: the video's speech replaced with Khmer speech, over its
//! own music and effects.
//!
//! ```text
//! hear       split the speech from the music (sherpa-onnx), and write down
//!            each line with its timing (whisper.cpp)
//! cast       who says each line, from the dialogue and the video's own
//!            captions, which also fix misheard words (Claude Code)
//! translate  each line into Khmer that fits its moment (Claude Code)
//! speak      each line in its actor's own voice, cloned from what they said
//!            (VoxPocket); a take that's silent, rushed or rambling is redone
//! fit        a line that still runs long is reworded shorter, never sped up,
//!            up to twice; then it spills into the silence after it
//! mix        every line at one loudness over the music, which dips under it
//! ```
//!
//! Its work is kept in VoxPocket's folder under `jobs/<video id>/`, so a Dub
//! stopped part-way picks up where it was, and only new lines are spoken.

mod hear;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use vidpipe_core::{Transform, TransformError, TransformInput, TransformOutput, TransformProgress};
use vidpipe_engine_claude::ClaudeCode;
use vidpipe_engine_voxpocket::{Folders, Progress, Script, SpokenLine, VoxPocket};

use hear::{Heard, HeardLine};

pub const DUB: &str = "Dub";

/// Khmer is spoken at about this many syllables a second.
const SYLLABLES_PER_SECOND: f64 = 5.0;
/// A line may run this much over its moment before it's reworded.
const TOLERANCE: f64 = 1.1;
const REWORDS: usize = 2;
/// How many more times a bad take is spoken before it's kept as it is.
const RETAKES: usize = 2;
/// The gap kept between two lines that would overlap.
const GAP: f64 = 0.05;
/// One character's lines closer than this are said as one.
const MERGE_GAP: f64 = 0.5;
/// How long lines said as one may get, in seconds, so the voice stays steady
/// and in time with the picture: once a sentence has ended, and before that,
/// where a cut would be heard.
const MERGE_MOST: f64 = 10.0;
const MERGE_MOST_MID_SENTENCE: f64 = 15.0;
/// Seconds of work per second of speech on an M1, for a guess before any
/// line is spoken: hearing, speaking, retakes, rewording and the mix.
const GUESS_WORK_PER_SECOND: f64 = 7.0;
/// About how much of an actor's own speech their voice is cloned from.
const CLIP_SECONDS: f64 = 6.0;

const CAST_PROMPT: &str = r#"You cast a Khmer dub. You get a video's spoken lines in order, each with its speaker's pitch in Hz (men are usually under 165, women over; 0 means unclear). Work out who says each line from the dialogue: who answers whom, how people address each other, and the pitch. A name or title said in a line ("Ellie, ...", "..., Mom") is who is being spoken to, so it is never the speaker. Ages or relations a speaker states are their own ("I'm 52" means the speaker is 52). Name characters by what the scene calls them. Use as few characters as the scene needs.
You may also get "captions": the video's own captions, where ">>" starts a new speaker. Their timing is rough but their words and speaker changes are reliable: use them to tell speakers apart, and to correct any line the speech recognition misheard.
"count" is how many lines there are: "lines" and "texts" must each have exactly that many entries, even for lines that look like noise.
Reply with only JSON: {"characters": [{"name": "Mom", "gender": "woman", "age": "middle"}], "lines": ["Mom", ...], "texts": ["I want her home by 10.", ...]}: one character name and one corrected line per input line, in order (unchanged if it was right). gender is "man" or "woman"; age is "young", "middle" or "old"."#;

const TRANSLATE_PROMPT: &str = "You translate the spoken lines of a short video into natural, \
    casual spoken Khmer for a Khmer dub. Each line has \"seconds\", the time it may take, and \
    \"syllables\", the most Khmer syllables that fit in it. Stay within the syllables: keep the \
    meaning and tone, drop filler. Write numbers as Khmer words, and everything else, names too, \
    in Khmer letters. Use the words and order a Khmer speaker would say out loud, such as ថ្ងៃ \
    before a day. Reply with only a JSON array of strings, one Khmer line per input line, in \
    order.";

const REWORD_PROMPT: &str = "You shorten lines of a Khmer dub that take too long to say. Each \
    has \"khmer\", the line, and \"syllables\", the most it may have. Reword each to fit: keep \
    the meaning and tone, drop what matters least. Reply with only a JSON array of strings, one \
    per input line, in order.";

/// The Dub Transform.
pub struct Dub {
    claude: ClaudeCode,
    voice: VoxPocket,
    /// VoxPocket's folder, which also holds Whisper and the separator.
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

    /// Who says each line, kept from the last run: a new cast would speak
    /// every line again.
    fn cast(&self, job: &Path, heard: &Heard, captions: &str) -> Result<Cast, TransformError> {
        let path = job.join("cast.json");
        if let Some(kept) = read_json::<Cast>(&path)
            && kept.lines.len() == heard.lines.len()
        {
            return Ok(kept);
        }
        let lines: Vec<_> = heard
            .lines
            .iter()
            .enumerate()
            .map(|(i, l)| serde_json::json!({"line": i, "text": l.text, "pitch": l.pitch.round()}))
            .collect();
        let count = heard.lines.len();
        let asked = serde_json::json!({"count": count, "lines": lines, "captions": captions});
        // A long scene sometimes comes back a line short: ask once more.
        let mut replies = Vec::new();
        let mut cast = loop {
            let reply = self.claude.ask(CAST_PROMPT, &asked.to_string())?;
            if let Some(cast) = json_object::<Cast>(&reply).filter(|c| c.lines.len() == count) {
                break cast;
            }
            replies.push(reply);
            if replies.len() == 2 {
                return Err(TransformError::new(replies.join("\n\n---\n\n")).with_cause(format!(
                    "Claude Code's cast couldn't be read: it didn't name who says each of the {count} lines."
                )));
            }
        };
        // A missing or blank correction keeps what was heard.
        cast.texts.resize(heard.lines.len(), String::new());
        for (text, line) in cast.texts.iter_mut().zip(&heard.lines) {
            if text.trim().is_empty() {
                text.clone_from(&line.text);
            }
        }
        write_json(&path, &cast)?;
        Ok(cast)
    }

    /// The Khmer lines, kept from the last run if the lines and the
    /// Instructions are the same.
    fn translate(
        &self,
        job: &Path,
        texts: &[String],
        slots: &[f64],
        instructions: &str,
    ) -> Result<Vec<String>, TransformError> {
        let path = job.join("khmer.json");
        if let Some(kept) = read_json::<Translation>(&path)
            && kept.instructions == instructions
            && kept.texts == texts
            && kept.lines.iter().all(|l| sayable(l))
        {
            return Ok(kept.lines);
        }
        let asked: Vec<_> = texts
            .iter()
            .zip(slots)
            .map(|(text, slot)| {
                serde_json::json!({
                    "text": text,
                    "seconds": (slot * 10.0).round() / 10.0,
                    "syllables": syllables(*slot),
                })
            })
            .collect();
        let system = with_instructions(TRANSLATE_PROMPT, instructions);
        let asked = serde_json::to_string(&asked).unwrap_or_default();
        let mut lines = self.ask_lines(&system, &asked)?;
        // Sometimes a line is missing, or has a slip like "ស៊univ": ask once more.
        if lines.len() != texts.len() || !lines.iter().all(|l| sayable(l)) {
            lines = self.ask_lines(&system, &asked)?;
        }
        if lines.len() != texts.len() {
            return Err(TransformError::new(lines.join("\n")).with_cause(format!(
                "Claude Code translated {} lines instead of {}.",
                lines.len(),
                texts.len()
            )));
        }
        write_json(
            &path,
            &Translation {
                instructions: instructions.to_owned(),
                texts: texts.to_vec(),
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

    /// Each character's voice, for VoxPocket to clone: their longest lines
    /// in the original speech, and the words said in them.
    fn actor_voices(
        &self,
        job: &Path,
        heard: &[HeardLine],
        texts: &[String],
        names: &[String],
    ) -> Result<(), TransformError> {
        let voices = job.join("voices");
        std::fs::create_dir_all(&voices).map_err(|e| disk(&voices, e))?;
        let mut done: Vec<&String> = Vec::new();
        for name in names {
            if done.contains(&name) {
                continue;
            }
            done.push(name);
            let theirs: Vec<usize> = (0..names.len()).filter(|&i| names[i] == *name).collect();
            let picked = clip_lines(heard, &theirs);
            let mut filter = String::new();
            for (n, &i) in picked.iter().enumerate() {
                let (start, end) = ((heard[i].start - 0.03).max(0.0), heard[i].end + 0.05);
                filter.push_str(&format!(
                    "[0:a]atrim={start:.3}:{end:.3},asetpts=N/SR/TB[p{n}];"
                ));
            }
            for n in 0..picked.len() {
                filter.push_str(&format!("[p{n}]"));
            }
            filter.push_str(&format!(
                "concat=n={}:v=0:a=1,aformat=channel_layouts=mono[out]",
                picked.len()
            ));
            self.ffmpeg(
                Command::new(&self.ffmpeg)
                    .args(["-loglevel", "error", "-y", "-i"])
                    .arg(job.join("voice.wav"))
                    .args(["-filter_complex", &filter, "-map", "[out]"])
                    .arg(voices.join(format!("{name}.wav"))),
            )?;
            let words: Vec<&str> = picked.iter().map(|&i| texts[i].as_str()).collect();
            let transcript = voices.join(format!("{name}.txt"));
            std::fs::write(&transcript, words.join(" ") + "\n")
                .map_err(|e| disk(&transcript, e))?;
        }
        Ok(())
    }

    /// Speaks every line, then speaks again the takes that came out bad, up
    /// to [`RETAKES`] times, each time ending the line a little differently:
    /// the same words and voice tend to fail the same way. A line still bad
    /// after that keeps its least bad take. Every take is kept on disk under
    /// its words, so after a restart nothing is spoken twice.
    fn speak(
        &self,
        job: &Path,
        lines: &[DubLine],
        progress: &mut dyn FnMut(TransformProgress),
        (from, to): (usize, usize),
        label: &str,
    ) -> Result<Vec<Take>, TransformError> {
        let folders = Folders {
            out: job.join("speech"),
            voices: job.join("voices"),
        };
        let total = lines.len().max(1);
        let chars: Vec<usize> = lines.iter().map(|l| l.khmer.chars().count()).collect();
        // Which ending each line is said with: 0 is as written.
        let mut ending = vec![0; lines.len()];
        // How bad each line's take was with each ending.
        let mut badness: Vec<Vec<f64>> = vec![Vec::new(); lines.len()];
        let mut redo: Vec<usize> = Vec::new();
        // The first pass takes most of the span, each retake a share of the
        // rest, so the bar only ever moves forward.
        let span = (to - from) as f64;
        let first_share = 0.7;
        let each = span * (1. - first_share) / RETAKES as f64;
        for retake in 0..=RETAKES + 1 {
            // After the last retake: one more pass, all kept takes, to put
            // each line's least bad take in place.
            let settle = retake == RETAKES + 1;
            if settle {
                let mut changed = false;
                for i in redo.iter().copied() {
                    let best = (0..badness[i].len())
                        .min_by(|&a, &b| badness[i][a].total_cmp(&badness[i][b]))
                        .unwrap_or(0);
                    changed |= best != ending[i];
                    ending[i] = best;
                }
                if !changed {
                    break;
                }
            }
            let said: Vec<DubLine> = lines
                .iter()
                .zip(&ending)
                .map(|(line, &e)| DubLine {
                    khmer: format!("{}{}", line.khmer.trim_end(), ENDINGS[e]),
                    ..line.clone()
                })
                .collect();
            let script = Script::parse(&script(&said)).map_err(|e| {
                TransformError::new(e.to_string()).with_cause("A Khmer line can't be spoken.")
            })?;
            let mut pace = Pace::default();
            let mut started = Instant::now();
            let (start, width) = match retake {
                0 => (from as f64, span * first_share),
                _ => (
                    from as f64 + span * first_share + each * (retake - 1).min(RETAKES - 1) as f64,
                    each,
                ),
            };
            let at =
                |done: usize, of: usize| (start + width * done as f64 / of.max(1) as f64) as usize;
            // On a retake only the bad lines are spoken, so count those.
            let wanted: Vec<usize> = if retake == 0 {
                (0..total).collect()
            } else {
                redo.clone()
            };
            let rest = |next: usize| -> Vec<usize> {
                wanted
                    .iter()
                    .filter(|&&i| i >= next)
                    .map(|&i| chars[i])
                    .collect()
            };
            let step_for = |index: usize| match retake {
                0 => format!("{label} {} of {total}", index + 1),
                _ => {
                    let k = wanted.iter().position(|&i| i == index).map_or(0, |k| k + 1);
                    format!("Speaking a bad take again, {k} of {}", wanted.len())
                }
            };
            let done_by = |index: usize| match retake {
                0 => index,
                _ => wanted.iter().filter(|&&i| i < index).count(),
            };
            let spoken = self
                .voice
                .speak(&script, &folders, &[], &mut |step| match step {
                    Progress::Loading => progress(report("Loading the voice", at(0, 1), None)),
                    Progress::Speaking { index } => {
                        started = Instant::now();
                        let left = pace.left(&rest(index));
                        progress(report(
                            &step_for(index),
                            at(done_by(index), wanted.len()),
                            left,
                        ));
                    }
                    Progress::Spoken { index, reused } => {
                        if !reused {
                            pace.spoke(chars[index], started.elapsed());
                        }
                        // A kept line passing by on a retake says nothing new.
                        if retake == 0 || wanted.contains(&index) {
                            let left = pace.left(&rest(index + 1));
                            progress(report(
                                &step_for(index),
                                at(done_by(index + 1), wanted.len()),
                                left,
                            ));
                        }
                    }
                    Progress::MakingVoice(_) => {}
                })
                .map_err(|e| TransformError::new(e.details).with_cause(e.cause))?;
            let takes: Vec<Take> = spoken.iter().map(|s| Take::of(s, &folders.out)).collect();
            if settle {
                return Ok(takes);
            }
            for &i in &wanted {
                badness[i].push(takes[i].badness);
            }
            redo = (0..takes.len()).filter(|&i| takes[i].bad()).collect();
            if redo.is_empty() {
                return Ok(takes);
            }
            if retake < RETAKES {
                for &i in &redo {
                    ending[i] = retake + 1;
                }
            }
        }
        unreachable!("the loop returns")
    }

    fn mix(
        &self,
        job: &Path,
        video: &Path,
        takes: &[Take],
        starts: &[f64],
        out: &Path,
    ) -> Result<(), TransformError> {
        let mut command = Command::new(&self.ffmpeg);
        command
            .args(["-loglevel", "error", "-y", "-i"])
            .arg(video)
            .arg("-i")
            .arg(job.join("background.wav"));
        for take in takes {
            command.arg("-i").arg(&take.file);
        }
        command.arg("-i").arg(job.join("voice.wav"));
        command
            .args(["-filter_complex", &mix_filter(takes, starts)])
            .args([
                "-map", "0:v", "-map", "[out]", "-c:v", "copy", "-c:a", "aac",
            ])
            .arg(out);
        self.ffmpeg(&mut command)
    }

    fn ffmpeg(&self, command: &mut Command) -> Result<(), TransformError> {
        hear::run(
            command,
            &self.ffmpeg,
            "ffmpeg couldn't work with the video.",
        )
    }
}

impl Transform for Dub {
    fn name(&self) -> &str {
        DUB
    }

    /// Its working folder: the audio split from the video, the takes.
    fn forget(&mut self, video_id: &str) {
        // A video ID is a plain name; never follow one out of the folder.
        if !video_id.is_empty() && !video_id.contains(['/', '\\', '.']) {
            let _ = std::fs::remove_dir_all(self.home.join("jobs").join(video_id));
        }
    }

    fn run(
        &mut self,
        input: &TransformInput,
        progress: &mut dyn FnMut(TransformProgress),
    ) -> Result<TransformOutput, TransformError> {
        let job = self.home.join("jobs").join(&input.video_id);
        std::fs::create_dir_all(&job).map_err(|e| disk(&job, e))?;
        progress(report("Hearing the speech", 0, None));
        let heard = hear::hear(&self.home, &self.ffmpeg, &job, &input.file)?;
        // Nothing to dub, or it's Khmer already.
        if heard.lines.is_empty() || heard.language == "km" {
            return Ok(TransformOutput::default());
        }
        // Before a word is spoken, the pace of a typical Mac.
        let speech: f64 = heard.lines.iter().map(|l| l.end - l.start).sum();
        let guess = Some(Duration::from_secs_f64(speech * GUESS_WORK_PER_SECOND));
        progress(report("Working out who says what", 15, guess));

        let cast = self.cast(&job, &heard, &hear::captions(&input.file))?;
        let names = character_names(&cast.lines);
        let slots = slots(&heard.lines);
        progress(report("Translating", 17, guess));
        let khmer = self.translate(&job, &cast.texts, &slots, &input.instructions)?;
        self.actor_voices(&job, &heard.lines, &cast.texts, &names)?;
        progress(report("Cutting each actor's voice", 19, guess));

        let mut lines = merge(&heard.lines, &names, &cast.texts, &khmer, &slots);
        let mut takes = self.speak(&job, &lines, progress, (20, 70), "Speaking")?;
        for round in 1..=REWORDS {
            let seconds: Vec<f64> = takes.iter().map(Take::seconds).collect();
            let slots: Vec<f64> = lines.iter().map(|l| l.slot).collect();
            // A bad take's length says nothing about the words'.
            let long: Vec<usize> = too_long(&seconds, &slots)
                .into_iter()
                .filter(|&i| !takes[i].bad())
                .collect();
            if long.is_empty() {
                break;
            }
            let asked: Vec<_> = long
                .iter()
                .map(|&i| {
                    serde_json::json!({
                        "khmer": lines[i].khmer,
                        "syllables": shorter_syllables(&lines[i].khmer, slots[i], seconds[i]),
                    })
                })
                .collect();
            let step = match long.len() {
                1 => "Rewording a long line".to_owned(),
                n => format!("Rewording {n} long lines"),
            };
            progress(report(&step, 60 + 10 * round, None));
            let system = with_instructions(REWORD_PROMPT, &input.instructions);
            let shorter =
                self.ask_lines(&system, &serde_json::to_string(&asked).unwrap_or_default())?;
            for (&i, line) in long.iter().zip(shorter) {
                lines[i].khmer = line;
            }
            let span = (60 + 10 * round, 70 + 10 * round);
            takes = self.speak(&job, &lines, progress, span, "Speaking the shorter lines")?;
        }
        progress(report("Mixing", 95, Some(Duration::from_secs(10))));

        let wanted: Vec<f64> = lines.iter().map(|l| l.start).collect();
        let seconds: Vec<f64> = takes.iter().map(Take::seconds).collect();
        let out = dubbed_name(&input.file);
        self.mix(&job, &input.file, &takes, &place(&wanted, &seconds), &out)?;
        Ok(TransformOutput {
            file: Some(out),
            description: None,
        })
    }
}

/// Claude Code's casting.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Cast {
    #[serde(default)]
    characters: Vec<serde_json::Value>,
    /// Each heard line's character.
    lines: Vec<String>,
    /// Each heard line, with misheard words corrected.
    #[serde(default)]
    texts: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct Translation {
    instructions: String,
    /// What was translated, so a corrected line is translated again.
    texts: Vec<String>,
    lines: Vec<String>,
}

/// One line of the dub: one or more heard lines, said as one.
#[derive(Debug, Clone, PartialEq)]
struct DubLine {
    start: f64,
    end: f64,
    /// The time it may take.
    slot: f64,
    character: String,
    khmer: String,
}

/// A spoken line: its file, and where in it the speech is. The model often
/// starts with half a second of silence, which would put the line late.
#[derive(Debug, Clone, PartialEq)]
struct Take {
    file: PathBuf,
    from: f64,
    to: f64,
    /// How far it is from a good take: 0 for good, else the seconds of
    /// speech it's short of or over (silent, rushed or rambling).
    badness: f64,
}

impl Take {
    fn of(line: &SpokenLine, out: &Path) -> Self {
        let file = out.join(&line.file);
        let (samples, rate) = hear::read_wav(&file).unwrap_or((Vec::new(), 1));
        let (from, to) = hear::audible(&samples, rate, 0.0, line.seconds);
        // A little either side, so no syllable is clipped.
        let (from, to) = ((from - 0.05).max(0.0), (to + 0.1).min(line.seconds));
        let voiced = voiced(&samples, rate);
        Self {
            file,
            from,
            to,
            badness: badness(&line.text, voiced),
        }
    }

    fn bad(&self) -> bool {
        self.badness > 0.0
    }

    fn seconds(&self) -> f64 {
        self.to - self.from
    }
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

/// One character's lines that follow each other closely become one, said in
/// one breath: two takes back to back sound cut up. A long speech is split
/// where a sentence ends.
fn merge(
    heard: &[HeardLine],
    names: &[String],
    texts: &[String],
    khmer: &[String],
    slots: &[f64],
) -> Vec<DubLine> {
    let mut merged: Vec<DubLine> = Vec::new();
    for (i, line) in heard.iter().enumerate() {
        let most = match i.checked_sub(1) {
            Some(before) if !ends_sentence(&texts[before]) => MERGE_MOST_MID_SENTENCE,
            _ => MERGE_MOST,
        };
        if let Some(last) = merged.last_mut()
            && last.character == names[i]
            && line.start - last.end < MERGE_GAP
            && line.end - last.start <= most
        {
            last.slot = line.start + slots[i] - last.start;
            last.end = line.end;
            last.khmer = format!("{} {}", last.khmer, khmer[i]);
            continue;
        }
        merged.push(DubLine {
            start: line.start,
            end: line.end,
            slot: slots[i],
            character: names[i].clone(),
            khmer: khmer[i].clone(),
        });
    }
    merged
}

fn ends_sentence(text: &str) -> bool {
    text.trim_end_matches(|c: char| c.is_whitespace() || "\"'”’)」』".contains(c))
        .ends_with(['.', '?', '!', '…', '。', '？', '！', '។'])
}

/// Whether the voice can say a Khmer line: it garbles Latin letters.
fn sayable(khmer: &str) -> bool {
    !khmer.contains(|c: char| c.is_ascii_alphabetic())
}

/// The cast's names as script names, which may only hold letters, digits,
/// `-` and `_`.
fn character_names(cast: &[String]) -> Vec<String> {
    let mut known: Vec<(&str, String)> = Vec::new();
    cast.iter()
        .map(|name| {
            if let Some((_, script)) = known.iter().find(|(n, _)| n == name) {
                return script.clone();
            }
            let mut script: String = name
                .chars()
                .filter(|c| c.is_alphanumeric())
                .flat_map(char::to_lowercase)
                .collect();
            if script.is_empty() || known.iter().any(|(_, s)| *s == script) {
                script = format!("speaker{}", known.len() + 1);
            }
            known.push((name, script.clone()));
            script
        })
        .collect()
}

/// Which of `theirs` to clone an actor's voice from: their longest lines,
/// until about [`CLIP_SECONDS`], in the order they were said.
fn clip_lines(heard: &[HeardLine], theirs: &[usize]) -> Vec<usize> {
    let took = |i: usize| heard[i].end - heard[i].start;
    let mut longest = theirs.to_vec();
    longest.sort_by(|&a, &b| took(b).total_cmp(&took(a)));
    let mut picked = Vec::new();
    let mut length = 0.0;
    for i in longest {
        if !picked.is_empty() && length + took(i) > CLIP_SECONDS {
            continue;
        }
        picked.push(i);
        length += took(i);
    }
    picked.sort_unstable();
    picked
}

/// Whether a take sounds like its words were said, from how long the voice
/// is heard in it: not silent or rushed (garbled, or cut short), nor far
/// longer than the words need (rambling). Khmer is said at about 15
/// characters a second.
fn badness(text: &str, voiced: f64) -> f64 {
    let chars = text.chars().count() as f64;
    let (least, most) = (chars / 22.0, chars / 8.0 + 1.0);
    (least - voiced).max(voiced - most).max(0.0)
}

/// How a line ends on each try: as written, then with a full stop, then
/// with an exclamation mark.
const ENDINGS: [&str; RETAKES + 1] = ["", "។", "!"];

/// How many seconds of a take are voiced: 20 ms frames louder than -36 dB.
fn voiced(samples: &[i16], rate: u32) -> f64 {
    let frame = (rate / 50).max(1) as usize;
    let loud = samples
        .chunks(frame)
        .filter(|f| {
            let power = f
                .iter()
                .map(|&s| (f64::from(s) / 32768.0).powi(2))
                .sum::<f64>();
            (power / f.len() as f64).sqrt() > 0.015
        })
        .count();
    loud as f64 * frame as f64 / f64::from(rate)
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

/// The lines as a VoxPocket script. Each character's voice is the clip
/// [`Dub::actor_voices`] cut, so the description is never used.
fn script(lines: &[DubLine]) -> String {
    let mut script = String::new();
    for line in lines {
        let head = format!("@{} = their actor's own voice\n", line.character);
        if !script.contains(&head) {
            script.push_str(&head);
        }
    }
    for line in lines {
        // A script line is one line, and can't start with a style's bracket.
        let text = line.khmer.split_whitespace().collect::<Vec<_>>().join(" ");
        let text = text.trim_start_matches(['(', ')', ' ']);
        let text = if text.is_empty() { "…" } else { text };
        script.push_str(&format!("{}: {text}\n", line.character));
    }
    script
}

/// Mixes input 1 (the background) with inputs 2.. (the takes). Each take is
/// cut to its speech, brought to one loudness, so no voice is buried, and
/// delayed to its start; the background is lowered, and lowered more under
/// speech. The last input, the original voice, lowers it too but is never
/// heard: a trace of it is left in the background, which would show where the
/// Khmer ends early. What lowers it is padded, or the background would end
/// with the last line.
fn mix_filter(takes: &[Take], starts: &[f64]) -> String {
    let mut filter = String::new();
    let mut labels = String::new();
    for (i, (take, start)) in takes.iter().zip(starts).enumerate() {
        let ms = (start * 1000.0).round() as u64;
        filter.push_str(&format!(
            "[{}:a]atrim={:.3}:{:.3},asetpts=PTS-STARTPTS,aresample=44100,\
             loudnorm=I=-14:TP=-1.5:LRA=7,aresample=44100,adelay={ms}:all=1[l{i}];",
            i + 2,
            take.from,
            take.to
        ));
        labels.push_str(&format!("[l{i}]"));
    }
    filter.push_str(&format!(
        "{labels}amix=inputs={}:normalize=0:duration=longest,asplit=2[v1][v2];\
         [v1][{}:a]amix=inputs=2:normalize=0:duration=longest,apad[key];\
         [1:a]volume=0.45[bg];\
         [bg][key]sidechaincompress=threshold=0.02:ratio=6:attack=15:release=350[duck];\
         [duck][v2]amix=inputs=2:normalize=0:duration=first[out]",
        takes.len(),
        takes.len() + 2
    ));
    filter
}

/// `clip.mp4` → `clip.km.mp4`, beside it.
fn dubbed_name(video: &Path) -> PathBuf {
    let stem = video.file_stem().unwrap_or_default().to_string_lossy();
    video.with_file_name(format!("{stem}.km.mp4"))
}

fn report(step: &str, percent: usize, remaining: Option<Duration>) -> TransformProgress {
    TransformProgress {
        step: Some(step.to_owned()),
        percent: Some(percent.min(100) as u8),
        remaining,
    }
}

/// How fast this Mac speaks, measured on the lines spoken so far, to say
/// how long the rest will take.
#[derive(Default)]
struct Pace {
    chars: usize,
    took: Duration,
}

impl Pace {
    fn spoke(&mut self, chars: usize, took: Duration) {
        self.chars += chars;
        self.took += took;
    }

    /// About how long `rest` takes to speak, and the mix after it; `None`
    /// until a line has been timed. Lines already spoken take no time, but
    /// there's no telling which those are ahead of time.
    fn left(&self, rest: &[usize]) -> Option<Duration> {
        (self.chars > 0).then(|| {
            let per_char = self.took.as_secs_f64() / self.chars as f64;
            Duration::from_secs_f64(per_char * rest.iter().sum::<usize>() as f64 + 10.0)
        })
    }
}

/// The JSON array of strings in `reply`, which may have words around it.
fn json_array(reply: &str) -> Option<Vec<String>> {
    let (start, end) = (reply.find('[')?, reply.rfind(']')?);
    serde_json::from_str(reply.get(start..=end)?).ok()
}

/// The JSON object in `reply`, which may have words around it.
fn json_object<T: for<'de> Deserialize<'de>>(reply: &str) -> Option<T> {
    let (start, end) = (reply.find('{')?, reply.rfind('}')?);
    serde_json::from_str(reply.get(start..=end)?).ok()
}

fn with_instructions(base: &str, instructions: &str) -> String {
    match instructions.trim() {
        "" => base.to_owned(),
        extra => format!("{base}\n\nThe Page owner's instructions, which come first: {extra}"),
    }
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

    fn line(start: f64, end: f64) -> HeardLine {
        HeardLine {
            start,
            end,
            text: "words".into(),
            pitch: 0.0,
        }
    }

    fn strings<const N: usize>(items: [&str; N]) -> Vec<String> {
        items.map(String::from).into()
    }

    #[test]
    fn a_line_may_run_until_just_before_the_next() {
        let lines = [line(1.0, 2.0), line(4.0, 4.5), line(4.6, 5.0)];
        let slots = slots(&lines);
        assert!((slots[0] - 2.9).abs() < 1e-9);
        // The next starts too soon: the line keeps its own length.
        assert!((slots[1] - 0.5).abs() < 1e-9);
        // The last gets a little after it.
        assert!((slots[2] - 1.9).abs() < 1e-9);
    }

    #[test]
    fn one_characters_close_lines_are_said_as_one() {
        let heard = [
            line(0.0, 1.0),
            line(1.2, 2.0),
            line(2.1, 3.0),
            line(5.0, 6.0),
        ];
        let names = strings(["mom", "mom", "ellie", "ellie"]);
        let khmer = strings(["ក", "ខ", "គ", "ឃ"]);
        let texts = strings(["Hey.", "You.", "What?", "Oh."]);
        let merged = merge(&heard, &names, &texts, &khmer, &slots(&heard));
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[0].khmer, "ក ខ");
        // Until just before Ellie starts.
        assert!((merged[0].slot - 2.0).abs() < 1e-9);
        // Ellie's two are 2 s apart: kept apart.
        assert_eq!(merged[1].khmer, "គ");
    }

    /// A narrator who never stops, as in a recipe: one 34 s line was cut off
    /// after 5 s and drifted from the picture.
    #[test]
    fn a_long_speech_is_split_where_sentences_end() {
        let heard = [
            line(0.1, 6.4),
            line(6.6, 12.9),
            line(13.2, 18.6),
            line(18.8, 25.5),
            line(25.6, 31.4),
            line(31.4, 33.3),
        ];
        let texts = strings([
            "Water from Mississippi River.",
            "Light and dark soy sauce,",
            "ground pepper. Let it sit for half an hour.",
            "Cook for 50 minutes in grandma's",
            "rice cooker. Done and",
            "dusted. Out of this world.\"",
        ]);
        let names = vec!["narrator".to_owned(); 6];
        let khmer = strings(["១", "២", "៣", "៤", "៥", "៦"]);
        let merged = merge(&heard, &names, &texts, &khmer, &slots(&heard));
        let said: Vec<&str> = merged.iter().map(|l| l.khmer.as_str()).collect();
        assert_eq!(said, ["១", "២ ៣", "៤ ៥ ៦"]);
        assert!(ends_sentence(&texts[5]), "a closing quote may follow");
    }

    #[test]
    fn a_line_with_latin_letters_cant_be_said() {
        assert!(!sayable("ល្ងសរ ទឹកស៊univមាន់ដែលសល់។"));
        assert!(sayable("ចំអិន ៥០ នាទី 50។"));
    }

    #[test]
    fn cast_names_become_script_names() {
        let cast = strings(["Mom", "Ellie's Date", "Mom", "???", "mom!"]);
        assert_eq!(
            character_names(&cast),
            ["mom", "elliesdate", "mom", "speaker3", "speaker4"]
        );
    }

    #[test]
    fn an_actors_voice_is_cut_from_their_longest_lines() {
        let heard = [
            line(0.0, 1.0),
            line(2.0, 6.0),
            line(7.0, 9.0),
            line(10.0, 11.5),
        ];
        // 4 s + 2 s fills it; then only lines that still fit.
        assert_eq!(clip_lines(&heard, &[0, 1, 2, 3]), vec![1, 2]);
        // One long line is taken whole.
        assert_eq!(clip_lines(&[line(0.0, 9.0)], &[0]), vec![0]);
    }

    #[test]
    fn silent_rushed_or_rambling_takes_are_bad() {
        let text = "ក".repeat(30);
        assert_eq!(badness(&text, 2.0), 0.0);
        assert!(
            badness(&text, 0.0) > badness(&text, 1.0),
            "silent is worse than rushed"
        );
        assert!(badness(&text, 1.0) > 0.0, "rushed");
        assert!(badness(&text, 6.0) > 0.0, "rambling");

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("take.wav");
        // Half a second of tone between two of silence, at 16 kHz.
        let mut samples = vec![0i16; 8000];
        samples.extend((0..8000).map(|i| if i % 40 < 20 { 8000 } else { -8000 }));
        samples.extend(vec![0i16; 8000]);
        let mut wav =
            b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\x3e\0\0\0\x7d\0\0\x02\0\x10\0data"
                .to_vec();
        wav.extend((samples.len() as u32 * 2).to_le_bytes());
        wav.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
        std::fs::write(&path, wav).unwrap();
        let line = SpokenLine {
            file: "take.wav".into(),
            character: "mom".into(),
            style: None,
            text: "ក".repeat(10),
            seconds: 1.5,
        };
        let take = Take::of(&line, dir.path());
        // Cut to the speech, a little either side.
        assert!(
            (take.from - 0.45).abs() < 0.03 && (take.to - 1.1).abs() < 0.03,
            "{take:?}"
        );
        assert!(!take.bad(), "0.5 s voiced suits 10 characters");
    }

    #[test]
    fn what_is_left_is_timed_at_the_pace_so_far() {
        let mut pace = Pace::default();
        assert_eq!(pace.left(&[30]), None, "nothing timed yet");
        pace.spoke(20, Duration::from_secs(10));
        // Half a second a character, and 10 s for the mix.
        assert_eq!(pace.left(&[30, 10]), Some(Duration::from_secs(30)));
        assert_eq!(pace.left(&[]), Some(Duration::from_secs(10)));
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
    fn the_script_parses_and_keeps_line_order() {
        let dub = |character: &str, khmer: &str| DubLine {
            start: 0.0,
            end: 1.0,
            slot: 1.0,
            character: character.into(),
            khmer: khmer.into(),
        };
        let source = script(&[dub("mom", "(សួស្តី\nបង"), dub("ellie", "  "), dub("mom", "ក")]);
        let script = Script::parse(&source).unwrap();
        let lines = script.lines();
        assert_eq!(
            (lines[0].character.as_str(), lines[0].text.as_str()),
            ("mom", "សួស្តី បង")
        );
        assert_eq!(lines[1].character, "ellie");
        assert_eq!(script.characters().len(), 2);
    }

    #[test]
    fn lines_are_evened_and_mixed_over_a_ducked_background() {
        let take = |from, to| Take {
            file: "a.wav".into(),
            from,
            to,
            badness: 0.0,
        };
        let filter = mix_filter(&[take(0.4, 1.2), take(0.0, 1.0)], &[0.5, 2.0]);
        assert!(
            filter.starts_with(
                "[2:a]atrim=0.400:1.200,asetpts=PTS-STARTPTS,aresample=44100,loudnorm="
            )
        );
        assert!(filter.contains("adelay=500:all=1[l0];[3:a]"));
        assert!(filter.contains("adelay=2000:all=1[l1];[l0][l1]amix=inputs=2"));
        // The original voice lowers the background too; padded, so the
        // background goes on after the last line.
        assert!(filter.contains("[v1][4:a]amix=inputs=2:normalize=0:duration=longest,apad[key]"));
        assert!(filter.contains("[bg][key]sidechaincompress"));
        assert!(filter.ends_with("[duck][v2]amix=inputs=2:normalize=0:duration=first[out]"));
    }

    #[test]
    fn forgetting_a_video_deletes_only_its_working_folder() {
        let home = tempfile::tempdir().unwrap();
        for id in ["111", "222"] {
            std::fs::create_dir_all(home.path().join("jobs").join(id).join("speech")).unwrap();
        }
        let mut dub = Dub::new(ClaudeCode::default(), home.path().into(), "ffmpeg".into());

        dub.forget("111");
        dub.forget("..");
        dub.forget("");

        assert!(!home.path().join("jobs/111").exists());
        assert!(home.path().join("jobs/222").exists());
    }

    #[test]
    fn claude_replies_are_read_with_words_around_them() {
        assert_eq!(
            json_array("Here:\n[\"ក\", \"ខ\"]\nDone."),
            Some(vec!["ក".into(), "ខ".into()])
        );
        assert_eq!(json_array("no list"), None);
        let cast: Cast = json_object(r#"Sure: {"lines": ["Mom"], "texts": ["Hi."]} ok"#).unwrap();
        assert_eq!(
            (cast.lines, cast.texts),
            (strings(["Mom"]), strings(["Hi."]))
        );
        assert_eq!(
            dubbed_name(Path::new("/l/abc.mp4")),
            PathBuf::from("/l/abc.km.mp4")
        );
    }
}
