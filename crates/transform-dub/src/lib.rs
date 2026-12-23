//! The Dub Transform: the video's speech replaced with Khmer speech, over its
//! own music and effects.
//!
//! ```text
//! hear       split the speech from the music (sherpa-onnx), and write down
//!            each line with its timing (whisper.cpp)
//! cast       who says each line, from pictures of their mouths, the dialogue
//!            and the video's own captions, which also fix misheard words
//!            (Claude Code)
//! merge      one actor's lines right after each other become one
//! translate  each line into Khmer that fits its moment (Claude Code)
//! speak      each line in its actor's own voice, cloned from what they said,
//!            and in the mood they said that very line in (VoxPocket); a take
//!            that's silent, cut short or rambling is redone
//! fit        a line that still runs long is reworded shorter, never sped up,
//!            up to twice; then it spills into the silence after it
//! mix        the lines, each as loud or soft as the actor was, with their
//!            laughs and gasps, over the music, which dips under them
//! ```
//!
//! Its work is kept in VoxPocket's folder under `jobs/<video id>/`, so a Dub
//! stopped part-way picks up where it was, and only new lines are spoken.

mod hear;
mod mix;
mod split;
mod wav;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use vidpipe_core::{
    Stop, Transform, TransformError, TransformInput, TransformOutput, TransformProgress,
};
use vidpipe_engine_claude::ClaudeCode;
use vidpipe_engine_voxpocket::{Clip, Folders, Progress, Script, SpokenLine, VoxPocket};

use hear::{Heard, HeardLine, ends_sentence};

pub const DUB: &str = "Dub";

/// Khmer is spoken at about this many syllables a second.
const SYLLABLES_PER_SECOND: f64 = 5.0;
/// A line may run this much over its moment before it's reworded.
const TOLERANCE: f64 = 1.1;
const REWORDS: usize = 2;
/// A line is written to end within this of the original's end, or people
/// would talk on with their mouths shut. It may still run up to the next line.
const SPILL: f64 = 1.0;
/// How many more times a bad take is spoken before it's kept as it is.
const RETAKES: usize = 2;
/// The gap kept between two lines that would overlap.
const GAP: f64 = 0.05;
/// One character's lines closer than this are said as one, or closer than
/// the second when the sentence goes on.
const MERGE_GAP: f64 = 0.5;
const MERGE_GAP_MID_SENTENCE: f64 = 1.0;
/// How long lines said as one may get, in seconds, so the voice stays steady
/// and in time with the picture: once a sentence has ended, and before that,
/// where a cut would be heard.
const MERGE_MOST: f64 = 10.0;
const MERGE_MOST_MID_SENTENCE: f64 = 15.0;
/// How long the work takes on an M1, in seconds, for a guess before any line
/// is spoken: hearing a second of the video, casting and translating it all,
/// and speaking a second of speech.
const HEARING: f64 = 1.25;
const WRITING: f64 = 45.0;
const SPEAKING: f64 = 2.5;
/// About how much of an actor's own speech their voice is cloned from, and the
/// most of a line that its mood is.
const CLIP_SECONDS: f64 = 6.0;
/// An actor quieter than this, from 0 to 1, is turned up to it for the voice
/// to copy, by so much at most.
const QUIET: f64 = 0.1;
const MOST_LOUDER: f64 = 10.0;

const CAST_PROMPT: &str = r#"You cast a Khmer dub: you work out who says each line of a video. You get its spoken lines in order: each has its number, when it's said ("from" and "to", in seconds), its speaker's pitch in Hz (men are usually under 165, women and children over; 0 means unclear) and its text. With each line come three pictures side by side: as it starts, halfway and as it ends.
Look at the mouths first. "talking" is who is seen saying the line, by their looks: lips that move between the pictures are talking, a listener's stay shut. It is "unseen" if the one speaking is out of the picture, turned away, or can't be told. What you see decides: never give a line to someone because it sounds like what they would say, as many videos are jokes where people swap roles. For an unseen speaker go by the dialogue: who answers whom, how people address each other, the pauses and the pitch. A name or title said in a line ("Ben, ...", "..., Dad") is who is being spoken to, so it is never the speaker. What a line says of its own speaker ("I'm 40") fits how they look.
Name characters by what the scene calls them: work out from the whole dialogue which name belongs to which face, and use one name for one face throughout. Use as few characters as the scene needs.
Speech recognition wrote the lines, so some words are misheard. If the pictures show the video's own subtitles, those are exact: take each line's words from them, in the language that's spoken. They can run ahead of the voice or behind it, though: a line keeps to its own words, and never gets those of the line before or after. Otherwise correct what makes no sense in the scene, in the same language. You may also get "captions", the video's own, where ">>" starts a new speaker: their timing is rough but their words and speaker changes are reliable. End every finished sentence with its mark (. ? !), and leave an unfinished one without.
If a line is only a sound, not words, such as a gasp ("Ah!", "あっ!"), a laugh, a sob or humming, or it's a song's lyrics, "who" is "".
"scene" tells the translator, in two or three sentences, what happens and how the characters stand to each other. You may get the "characters" and "scene" you wrote for the lines before: use the same names, and make the scene cover all of it.
Reply with only JSON: {"characters": [{"name": "Ben", "looks": "bearded man in a red cap", "gender": "man", "age": "middle"}, ...], "lines": [{"line": 0, "talking": "bearded man in a red cap", "who": "Ben", "text": "Where did you park?"}, ...], "scene": "..."}, with one entry in "lines" for each line number in "wanted". gender is "man" or "woman"; age is "child", "young", "middle" or "old"."#;

const TRANSLATE_PROMPT: &str = r#"You write the Khmer script of a dub, from a short video's spoken lines. Read all of it first, and "scene", which says what happens: who speaks to whom, and how they stand to each other. Then write what a Khmer speaker would really say there: casual, spoken Khmer, not word for word.
Each line has its number, "who" says it, its "text", the "seconds" it may take, and "syllables", the most Khmer syllables that fit. Stay within the syllables: keep the meaning and tone, drop filler. "characters" says who is a man or a woman, and how old: choose words that suit, such as បាទ from a man and ចាស from a woman, and what each would call the other, and keep to that until things change between them. "I" and "you" turn into those names, so mind who speaks and to whom: what is said of one of them must not end up said of the other.
The voice says each line with the actor's own feeling, so the words must carry it too: write what someone that angry, shy, shocked or in love would blurt out, with the small words that show it, such as អូ៎, ហេ៎, ណា៎, ហ៎, ម៉េច or ចុះ where they fit, and ! or ? where the voice rises.
It is read aloud, so write whole words only: no stutters, nothing trailing off in "...", and a word said twice written twice, never with ៗ. Write numbers as Khmer words, and everything else, names too, in Khmer letters: no digits or Latin letters. Use the words and order a Khmer speaker would say out loud, such as ថ្ងៃ before a day.
Reply with only JSON: {"lines": [{"line": 0, "text": "ឯងចតឡាននៅណា?"}, ...]}, with one entry for each line number in "wanted"."#;

const REWORD_PROMPT: &str = r#"You shorten lines of a Khmer dub that take too long to say. Each has its number, its "original" words, "khmer", the line now, and "syllables", the most it may have. Reword each to fit: keep the meaning and feeling, drop what matters least. It is read aloud, so write numbers as Khmer words, no Latin letters, no "...", and a word said twice twice, never with ៗ.
Reply with only JSON: {"lines": [{"line": 0, "text": "..."}, ...]}, with one entry for each line number in "wanted"."#;

/// How many lines Claude Code is asked about at once, so a long video's
/// answer isn't cut off, and how many times in a row it may answer none.
const ASK_ABOUT: usize = 60;
const ASKS: usize = 3;
/// How long one of those answers may take.
const ANSWER_WITHIN: Duration = Duration::from_secs(600);
/// Who writes the Khmer: clearly better at it than the model that casts.
const WRITER: &str = "opus";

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
            claude: claude.with_timeout(ANSWER_WITHIN),
            voice: VoxPocket::in_folder(&home),
            home,
            ffmpeg,
        }
    }

    /// Who says each line, and its words put right. Sounds that aren't words
    /// are left out, so the dub keeps them as they are.
    fn cast(
        &self,
        job: &Path,
        video: &Path,
        heard: &Heard,
        stop: &Stop,
    ) -> Result<Cast, TransformError> {
        let captions = hear::captions(video);
        let tenth = |t: f64| (t * 10.0).round() / 10.0;
        let lines: Vec<_> = heard
            .lines
            .iter()
            .enumerate()
            .map(|(i, l)| {
                serde_json::json!({
                    "line": i,
                    "from": tenth(l.start),
                    "to": tenth(l.end),
                    "pitch": l.pitch.round(),
                    "text": l.text,
                })
            })
            .collect();
        let said = ask(
            &self.claude,
            &job.join("cast.json"),
            CAST_PROMPT,
            serde_json::json!({"lines": lines, "captions": captions}),
            |i| hear::pictures(&self.ffmpeg, job, video, &heard.lines[i], stop),
            |a| a.who.is_empty() || !a.text.trim().is_empty(),
        )?;
        let mut cast = Cast {
            scene: said.scene,
            characters: said.characters,
            ..Cast::default()
        };
        for (heard, said) in heard.lines.iter().zip(said.lines) {
            if !said.who.is_empty() {
                cast.who.push(said.who);
                cast.lines.push(HeardLine {
                    text: said.text,
                    ..heard.clone()
                });
            }
        }
        Ok(cast)
    }

    /// Writes each line in Khmer.
    fn translate(
        &self,
        job: &Path,
        cast: &Cast,
        lines: &mut [DubLine],
        instructions: &str,
    ) -> Result<(), TransformError> {
        let asked: Vec<_> = lines
            .iter()
            .enumerate()
            .map(|(i, l)| {
                serde_json::json!({
                    "line": i,
                    "who": l.who,
                    "text": l.text,
                    "seconds": (l.slot * 10.0).round() / 10.0,
                    "syllables": syllables(l.slot.min(l.end - l.start + SPILL)),
                })
            })
            .collect();
        let khmer = ask(
            &self.claude.clone().with_model(WRITER),
            &job.join("khmer.json"),
            &with_instructions(TRANSLATE_PROMPT, instructions),
            serde_json::json!({
                "scene": cast.scene, "characters": cast.characters, "lines": asked,
            }),
            |_| None,
            |a| sayable(&a.text),
        )?;
        for (line, khmer) in lines.iter_mut().zip(khmer.lines) {
            line.khmer = khmer.text;
        }
        Ok(())
    }

    /// What the voice copies, cut from the original speech with the words said
    /// in it. For each character, their longest lines: that's who it is. And
    /// for each line, the actor saying that very line: that's how it's said,
    /// which this returns.
    fn clips(
        &self,
        job: &Path,
        cast: &Cast,
        lines: &[DubLine],
    ) -> Result<Vec<Clip>, TransformError> {
        let (voice, rate) = read_speech(&job.join("voice.wav"))?;
        let at = |t: f64| ((t.max(0.0) * f64::from(rate)) as usize).min(voice.len());
        // A little either side, so no syllable is clipped.
        let cut = |start: f64, end: f64| &voice[at(start - 0.03)..at(end + 0.05)];
        // A take is as loud as what it copies, and one that's too quiet is
        // taken for a bad one: so an actor who's quiet is turned up.
        let louder = |who: &str| {
            let theirs = lines.iter().filter(|l| l.who == who);
            let usual = mix::usual(theirs.map(|l| mix::loudness(cut(l.start, l.end), rate)));
            (QUIET / usual).clamp(1.0, MOST_LOUDER)
        };
        let save = |path: &Path, sound: &[i16], gain: f64| {
            let sound: Vec<i16> = sound
                .iter()
                .map(|&s| (f64::from(s) * gain) as i16)
                .collect();
            wav::write(path, &sound, rate).map_err(|e| disk(path, e))
        };
        let (voices, moods) = (job.join("voices"), job.join("moods"));
        for folder in [&voices, &moods] {
            std::fs::create_dir_all(folder).map_err(|e| disk(folder, e))?;
        }

        let names = character_names(&cast.who);
        let mut done: Vec<&String> = Vec::new();
        for (name, who) in names.iter().zip(&cast.who) {
            if done.contains(&name) {
                continue;
            }
            done.push(name);
            let theirs: Vec<usize> = (0..names.len()).filter(|&i| names[i] == *name).collect();
            let picked = clip_lines(&cast.lines, &theirs);
            let picked = || picked.iter().map(|&i| &cast.lines[i]);
            let sound: Vec<&[i16]> = picked().map(|l| cut(l.start, l.end)).collect();
            save(
                &voices.join(format!("{name}.wav")),
                &sound.concat(),
                louder(who),
            )?;
            let words: Vec<&str> = picked().map(|l| l.text.as_str()).collect();
            let transcript = voices.join(format!("{name}.txt"));
            std::fs::write(&transcript, words.join(" ") + "\n")
                .map_err(|e| disk(&transcript, e))?;
        }
        lines
            .iter()
            .enumerate()
            .map(|(i, line)| {
                let audio = moods.join(format!("{i}.wav"));
                let (end, words) = line.like.clone();
                save(&audio, cut(line.start, end), louder(&line.who))?;
                Ok(Clip { audio, words })
            })
            .collect()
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
        moods: &[Clip],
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
            // The last try is in the actor's steady voice, not the line's own
            // mood: some are too short to copy, or half drowned out.
            let like = |(mood, &e): (&Clip, &usize)| (e < RETAKES).then(|| mood.clone());
            let script = script.like(moods.iter().zip(&ending).map(like));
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

    /// The video with the takes, each from its `starts`, over its own sound.
    #[allow(clippy::too_many_arguments)]
    fn mix(
        &self,
        job: &Path,
        video: &Path,
        lines: &[DubLine],
        takes: &[Take],
        starts: &[f64],
        out: &Path,
        stop: &Stop,
    ) -> Result<(), TransformError> {
        let (voice, speech) = (job.join("voice.wav"), job.join("speech.wav"));
        let (original, rate) = read_speech(&voice)?;
        let said = mix::speech(&original, rate, lines, takes, starts);
        wav::write(&speech, &said, rate).map_err(|e| disk(&speech, e))?;
        let mut command = Command::new(&self.ffmpeg);
        command.args(["-loglevel", "error", "-y"]);
        for input in [video, &job.join("background.wav"), &speech, &voice] {
            command.arg("-i").arg(input);
        }
        command
            .args(["-filter_complex", mix::FILTER])
            .args(["-map", "0:v", "-map", "[out]", "-c:v", "copy"])
            .args(["-c:a", "aac", "-b:a", "192k"])
            .arg(out);
        self.ffmpeg(stop, &mut command)?;
        let _ = std::fs::remove_file(speech);
        Ok(())
    }

    fn ffmpeg(&self, stop: &Stop, command: &mut Command) -> Result<(), TransformError> {
        hear::run(
            command,
            &self.ffmpeg,
            "ffmpeg couldn't work with the video.",
            stop,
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
        stop: &Stop,
        progress: &mut dyn FnMut(TransformProgress),
    ) -> Result<TransformOutput, TransformError> {
        self.claude = self.claude.clone().with_stop(stop);
        self.voice = self.voice.clone().with_stop(stop);
        let job = self.home.join("jobs").join(&input.video_id);
        std::fs::create_dir_all(&job).map_err(|e| disk(&job, e))?;
        let mut hearing = |step: &str, done: f64, length: f64| {
            // Someone speaks for about half of a video.
            let left = length * (HEARING * (1.0 - done) + SPEAKING / 2.0) + WRITING;
            let left = Duration::from_secs_f64(left);
            progress(report(step, (done * 30.0) as usize, Some(left)));
        };
        let video = &input.file;
        let heard = hear::hear(&self.home, &self.ffmpeg, &job, video, stop, &mut hearing)?;
        // Nothing to dub, or it's Khmer already.
        if heard.lines.is_empty() || heard.language == "km" {
            return Ok(TransformOutput::default());
        }
        let speech: f64 = heard.lines.iter().map(|l| l.end - l.start).sum();
        let left = |writing: f64| Some(Duration::from_secs_f64(writing + speech * SPEAKING));
        progress(report("Working out who says what", 30, left(WRITING)));

        let cast = self.cast(&job, video, &heard, stop)?;
        // Only sounds, no words.
        if cast.lines.is_empty() {
            return Ok(TransformOutput::default());
        }
        let mut lines = merge(&cast.lines, &cast.who, &slots(&cast.lines));
        progress(report("Translating", 42, left(WRITING / 2.0)));
        self.translate(&job, &cast, &mut lines, &input.instructions)?;
        progress(report("Cutting each actor's voice", 54, left(0.0)));
        let moods = self.clips(&job, &cast, &lines)?;

        let mut takes = self.speak(&job, &lines, &moods, progress, (55, 85), "Speaking")?;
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
                .enumerate()
                .map(|(n, &i)| {
                    serde_json::json!({
                        "line": n,
                        "original": lines[i].text,
                        "khmer": lines[i].khmer,
                        "syllables": shorter_syllables(&lines[i].khmer, slots[i], seconds[i]),
                    })
                })
                .collect();
            let step = match long.len() {
                1 => "Rewording a long line".to_owned(),
                n => format!("Rewording {n} long lines"),
            };
            let from = 80 + 5 * round;
            progress(report(&step, from, None));
            let shorter = ask(
                &self.claude.clone().with_model(WRITER),
                &job.join(format!("shorter{round}.json")),
                &with_instructions(REWORD_PROMPT, &input.instructions),
                serde_json::json!({"scene": cast.scene, "lines": asked}),
                |_| None,
                |a| sayable(&a.text),
            )?;
            for (&i, line) in long.iter().zip(shorter.lines) {
                lines[i].khmer = line.text;
            }
            let label = "Speaking the shorter lines";
            takes = self.speak(&job, &lines, &moods, progress, (from, from + 5), label)?;
        }
        progress(report("Mixing", 95, Some(Duration::from_secs(10))));

        let wanted: Vec<f64> = lines.iter().map(|l| l.start).collect();
        let seconds: Vec<f64> = takes.iter().map(Take::seconds).collect();
        let out = dubbed_name(video);
        let starts = place(&wanted, &seconds);
        self.mix(&job, video, &lines, &takes, &starts, &out, stop)?;
        Ok(TransformOutput {
            file: Some(out),
            description: None,
        })
    }
}

/// What Claude Code says about each of a `scene`'s "lines", asked for some at
/// a time, with a `picture` of each if there is one, and again for any it left
/// out or that aren't `good`. Kept at `path`, for when the same is asked again.
fn ask(
    claude: &ClaudeCode,
    path: &Path,
    system: &str,
    mut scene: serde_json::Value,
    picture: impl Fn(usize) -> Option<Vec<u8>>,
    good: impl Fn(&Answer) -> bool,
) -> Result<Reply, TransformError> {
    let asked = format!("{system}\n\n{scene}");
    if let Some(kept) = read_json::<Kept>(path).filter(|k| k.asked == asked) {
        return Ok(kept.reply);
    }
    let count = scene["lines"].as_array().map_or(0, Vec::len);
    let mut answers: Vec<Option<Answer>> = vec![None; count];
    let mut all = Reply::default();
    let mut failed: Vec<String> = Vec::new();
    loop {
        let wanted: Vec<usize> = (0..count)
            .filter(|&i| !answers[i].as_ref().is_some_and(&good))
            .take(ASK_ABOUT)
            .collect();
        if wanted.is_empty() || failed.len() == ASKS {
            break;
        }
        scene["wanted"] = serde_json::json!(wanted);
        let pictures: Vec<_> = wanted
            .iter()
            .filter_map(|&i| Some((format!("Line {i}:"), picture(i)?)))
            .collect();
        let said = claude.ask_showing(system, &scene.to_string(), &pictures)?;
        let reply: Reply = json_object(&said).unwrap_or_default();
        if !reply.characters.is_empty() {
            scene["characters"] = serde_json::json!(reply.characters);
            all.characters = reply.characters;
        }
        if !reply.scene.is_empty() {
            scene["scene"] = serde_json::json!(reply.scene);
            all.scene = reply.scene;
        }
        for answer in reply.lines {
            if wanted.contains(&answer.line) {
                let line = answer.line;
                answers[line] = Some(answer);
            }
        }
        if wanted
            .iter()
            .any(|&i| answers[i].as_ref().is_some_and(&good))
        {
            failed.clear();
        } else {
            failed.push(said);
        }
    }
    // One that's not good is better than none.
    all.lines = answers.into_iter().flatten().collect();
    if all.lines.len() < count {
        return Err(
            TransformError::new(failed.join("\n\n---\n\n")).with_cause(format!(
                "Claude Code's answer couldn't be read: it covers {} of {count} lines.",
                all.lines.len()
            )),
        );
    }
    let kept = Kept { asked, reply: all };
    write_json(path, &kept)?;
    Ok(kept.reply)
}

/// What Claude Code says about one line.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Answer {
    line: usize,
    /// Who says it; empty if it's only a sound.
    #[serde(default)]
    who: String,
    /// Its words: corrected, or in Khmer.
    #[serde(default)]
    text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Reply {
    #[serde(default)]
    scene: String,
    #[serde(default)]
    characters: Vec<serde_json::Value>,
    #[serde(default)]
    lines: Vec<Answer>,
}

#[derive(Serialize, Deserialize)]
struct Kept {
    asked: String,
    reply: Reply,
}

/// Who says what.
#[derive(Debug, Default)]
struct Cast {
    /// What happens, for the translator.
    scene: String,
    /// Each one's name, gender and age.
    characters: Vec<serde_json::Value>,
    /// Who says each line.
    who: Vec<String>,
    /// The lines with words in them, misheard ones corrected.
    lines: Vec<HeardLine>,
}

/// One line of the dub: one or more heard lines, said as one.
#[derive(Debug, Clone, PartialEq)]
struct DubLine {
    start: f64,
    end: f64,
    /// The time it may take.
    slot: f64,
    who: String,
    /// Their name in the voice's script.
    character: String,
    text: String,
    /// The part of it whose mood the voice copies: when that ends, and its words.
    like: (f64, String),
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
        let (samples, rate) = wav::read(&file).unwrap_or((Vec::new(), 1));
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
fn merge(heard: &[HeardLine], who: &[String], slots: &[f64]) -> Vec<DubLine> {
    let mut merged: Vec<DubLine> = Vec::new();
    for ((line, slot), (who, character)) in heard
        .iter()
        .zip(slots)
        .zip(who.iter().zip(character_names(who)))
    {
        if let Some(last) = merged.last_mut()
            && last.who == *who
            && let (gap, most) = match ends_sentence(&last.text) {
                true => (MERGE_GAP, MERGE_MOST),
                false => (MERGE_GAP_MID_SENTENCE, MERGE_MOST_MID_SENTENCE),
            }
            && line.start - last.end < gap
            && line.end - last.start <= most
        {
            last.slot = line.start + slot - last.start;
            last.end = line.end;
            last.text = format!("{} {}", last.text, line.text);
            if line.end - last.start <= CLIP_SECONDS {
                last.like = (line.end, last.text.clone());
            }
            continue;
        }
        merged.push(DubLine {
            start: line.start,
            end: line.end,
            slot: *slot,
            who: who.clone(),
            character,
            text: line.text.clone(),
            like: (line.end, line.text.clone()),
            khmer: String::new(),
        });
    }
    merged
}

/// Whether the voice can say a Khmer line: it garbles any other letters,
/// digits, the sign for a word said twice, and what trails off.
fn sayable(khmer: &str) -> bool {
    let khmer_letter = |c: char| ('\u{1780}'..='\u{17DD}').contains(&c);
    khmer.contains(khmer_letter)
        && !khmer.contains(|c: char| c.is_alphanumeric() && !khmer_letter(c))
        && !khmer.contains(['ៗ', '…'])
        && !khmer.contains("..")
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
/// longer than the words need (rambling). Khmer is said at about 20
/// characters a second, 26 by someone in a hurry, and a take that's cut short
/// comes to 40 or more.
fn badness(text: &str, voiced: f64) -> f64 {
    let chars = text.chars().count() as f64;
    let (least, most) = (chars / 30.0, chars / 8.0 + 1.0);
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
/// [`Dub::clips`] cut, so the description is never used.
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

/// The video's speech, split from the rest.
fn read_speech(path: &Path) -> Result<(Vec<i16>, u32), TransformError> {
    wav::read(path).ok_or_else(|| {
        TransformError::new(format!("Couldn't read {}", path.display()))
            .with_cause("Relay couldn't use the video's speech.")
    })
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

    fn said(start: f64, end: f64, text: &str) -> HeardLine {
        HeardLine {
            start,
            end,
            text: text.into(),
            pitch: 0.0,
        }
    }

    fn line(start: f64, end: f64) -> HeardLine {
        said(start, end, "words")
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
            said(0.0, 1.0, "Hey."),
            said(1.2, 2.0, "You."),
            said(2.1, 3.0, "What?"),
            said(5.0, 6.0, "Oh,"),
            said(6.8, 7.5, "you."),
            said(8.4, 9.0, "Yes,"),
            said(10.2, 11.0, "me."),
        ];
        let who = strings(["Mom", "Mom", "Ellie", "Ellie", "Ellie", "Mom", "Mom"]);
        let merged = merge(&heard, &who, &slots(&heard));
        let texts: Vec<&str> = merged.iter().map(|l| l.text.as_str()).collect();
        // Ellie's are 2 s apart, but a pause inside a sentence doesn't part
        // it, unless it's a second or more.
        assert_eq!(texts, ["Hey. You.", "What?", "Oh, you.", "Yes,", "me."]);
        // Until just before Ellie starts.
        assert!((merged[0].slot - 2.0).abs() < 1e-9);
        assert_eq!(
            (merged[1].who.as_str(), merged[1].character.as_str()),
            ("Ellie", "ellie")
        );
    }

    /// A narrator who never stops, as in a recipe: one 34 s line was cut off
    /// after 5 s and drifted from the picture.
    #[test]
    fn a_long_speech_is_split_where_sentences_end() {
        let heard = [
            said(0.1, 6.4, "Water from Mississippi River."),
            said(6.6, 12.9, "Light and dark soy sauce,"),
            said(13.2, 18.6, "ground pepper. Let it sit for half an hour."),
            said(18.8, 25.5, "Cook for 50 minutes in grandma's"),
            said(25.6, 31.4, "rice cooker. Done and"),
            said(31.4, 33.3, "dusted. Out of this world.\""),
        ];
        let who = vec!["Narrator".to_owned(); 6];
        let merged = merge(&heard, &who, &slots(&heard));
        let starts: Vec<f64> = merged.iter().map(|l| l.start).collect();
        assert_eq!(starts, [0.1, 6.6, 18.8]);
        assert!(ends_sentence(&heard[5].text), "a closing quote may follow");
    }

    #[test]
    fn only_khmer_letters_can_be_said() {
        assert!(sayable("ចំអិន ហាសិប នាទី។ ផ្សេងផ្សេង!"));
        assert!(!sayable("ផ្សេងៗ!"));
        assert!(!sayable("ច... ចាស!"));
        assert!(!sayable("ល្ងសរ ទឹកស៊univមាន់ដែលសល់។"));
        assert!(!sayable("ចំអិន 50 នាទី"));
        assert!(!sayable("ចំអិន ៥០ នាទី"));
        assert!(!sayable("第三 ត្រីមាស"));
        assert!(!sayable(" … "));
    }

    /// A `claude` that answers each call with the next of `replies`, and
    /// writes down what it was asked.
    #[cfg(unix)]
    fn fake_claude(dir: &Path, replies: &[serde_json::Value]) -> ClaudeCode {
        use std::os::unix::fs::PermissionsExt;
        for (i, reply) in replies.iter().enumerate() {
            let result = serde_json::json!({
                "type": "result", "is_error": false, "result": format!("Here: {reply}"),
            });
            std::fs::write(dir.join(format!("reply{i}")), format!("{result}\n")).unwrap();
        }
        let claude = dir.join("claude");
        let d = dir.display();
        std::fs::write(
            &claude,
            format!(
                "#!/bin/sh\nn=$(ls {d}/asked* 2>/dev/null | wc -l | tr -d ' ')\n\
                 cat > {d}/asked$n\ncat {d}/reply$n\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&claude, PermissionsExt::from_mode(0o755)).unwrap();
        ClaudeCode::new(claude)
    }

    #[cfg(unix)]
    #[test]
    fn a_line_claude_leaves_out_or_gets_wrong_is_asked_for_again() {
        let dir = tempfile::tempdir().unwrap();
        let line = |line: usize, text: &str| serde_json::json!({"line": line, "text": text});
        let claude = fake_claude(
            dir.path(),
            &[
                serde_json::json!({"scene": "A home.", "characters": [{"name": "Mom"}],
                    "lines": [line(0, "ក"), line(2, "OK"), line(9, "ក")]}),
                serde_json::json!({"lines": [line(1, "ខ"), line(2, "គ")]}),
            ],
        );
        let ask = || {
            ask(
                &claude,
                &dir.path().join("kept.json"),
                "system",
                serde_json::json!({"lines": ["a", "b", "c"]}),
                |_| None,
                |a| sayable(&a.text),
            )
            .unwrap()
        };
        let reply = ask();
        let texts: Vec<&str> = reply.lines.iter().map(|a| a.text.as_str()).collect();
        assert_eq!(texts, ["ក", "ខ", "គ"]);
        assert_eq!(reply.characters.len(), 1);
        let asked = |n: usize| -> serde_json::Value {
            let asked = std::fs::read(dir.path().join(format!("asked{n}"))).unwrap();
            serde_json::from_slice(&asked).unwrap()
        };
        assert_eq!(asked(0)["wanted"], serde_json::json!([0, 1, 2]));
        assert_eq!(asked(1)["wanted"], serde_json::json!([1, 2]));
        assert_eq!(asked(1)["characters"][0]["name"], "Mom");
        assert_eq!(asked(1)["scene"], "A home.");
        // The same again is answered from what was kept: there's no reply2.
        assert_eq!(ask(), reply);
    }

    #[cfg(unix)]
    #[test]
    fn a_line_claude_never_answers_fails_the_dub() {
        let dir = tempfile::tempdir().unwrap();
        let none = serde_json::json!({"lines": []});
        let claude = fake_claude(dir.path(), &[none.clone(), none.clone(), none]);
        let kept = dir.path().join("kept.json");
        let scene = serde_json::json!({"lines": ["a", "b"]});
        let error = ask(&claude, &kept, "system", scene, |_| None, |_| true).unwrap_err();
        assert_eq!(
            error.cause.as_deref(),
            Some("Claude Code's answer couldn't be read: it covers 0 of 2 lines.")
        );
        assert!(!kept.exists());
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
            badness(&text, 0.0) > badness(&text, 0.7),
            "silent is worse than rushed"
        );
        assert_eq!(badness(&text, 1.2), 0.0, "quick, but whole");
        assert!(badness(&text, 0.7) > 0.0, "cut short");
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
    fn the_voice_copies_the_actor_and_how_they_say_each_line() {
        // Each second of the video is as loud as its number, times this. An
        // actor who's quiet is turned up ten times at most.
        for (loud, copied) in [(2000, 2000), (2, 20)] {
            let home = tempfile::tempdir().unwrap();
            let dub = Dub::new(ClaudeCode::default(), home.path().into(), "ffmpeg".into());
            let voice: Vec<i16> = (0..1000).map(|i| i / 100 * loud).collect();
            wav::write(&home.path().join("voice.wav"), &voice, 100).unwrap();
            let cast = Cast {
                who: strings(["Mom", "Ellie", "Mom"]).to_vec(),
                lines: vec![line(1.0, 2.0), line(3.0, 4.0), line(5.0, 8.0)],
                ..Cast::default()
            };
            let lines = merge(&cast.lines, &cast.who, &slots(&cast.lines));

            let moods = dub.clips(home.path(), &cast, &lines).unwrap();

            // Each has the end of the second before, and the start of the next.
            let seconds = |path: &Path| -> Vec<i16> {
                let (mut sound, _) = wav::read(path).unwrap();
                sound.dedup();
                sound.iter().map(|s| s / copied).collect()
            };
            let mom = home.path().join("voices/mom.wav");
            assert_eq!(seconds(&mom), [0, 1, 2, 4, 5, 6, 7, 8]);
            let said: Vec<_> = moods.iter().map(|m| seconds(&m.audio)).collect();
            assert_eq!(said, [vec![0, 1, 2], vec![2, 3, 4], vec![4, 5, 6, 7, 8]]);
        }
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
            who: character.into(),
            character: character.into(),
            text: String::new(),
            like: (1.0, String::new()),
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
    fn a_dub_goes_beside_its_video() {
        assert_eq!(
            dubbed_name(Path::new("/l/abc.mp4")),
            PathBuf::from("/l/abc.km.mp4")
        );
    }
}
