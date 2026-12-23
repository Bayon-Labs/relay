//! Hearing: the speech split from the music, and each line written down with
//! its timing and pitch. Also the video's own captions, when Fetch saved any.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use vidpipe_core::{Stop, TransformError};
use vidpipe_engine_voxpocket::native;

use crate::{disk, read_json, split, wav, write_json};

/// How much of the hearing is splitting the speech from the music.
const SPLITTING: f64 = 0.6;
/// Whisper's time for a word is about this long after the word starts.
const LAG: f64 = 0.15;
/// The voice can start this much earlier than that, as in a drawn-out word,
const EARLIER: f64 = 0.45;
/// or this much later.
const LATER: f64 = 0.2;
/// Silence this long parts two lines, even inside a sentence: not every
/// language ends one with a mark.
const PAUSE: f64 = 0.5;
/// Voice within this of a line that nobody else has is part of it.
const NEAR: f64 = 1.0;
/// How loud words are next to a line's loudest moment, at least: 16 dB under.
const WORDS: f64 = 0.16;
/// Frames of 20 ms, and how loud a voice is in one at most: -36 dB.
const FRAMES_PER_SECOND: u32 = 50;
const LOUD: f64 = 0.015;

/// Whisper writes like the example it's given: without one it can leave the
/// full stops out of a whole video. In any language but the video's own,
/// though, it translates or loops, so a language not here gets none.
const EXAMPLES: [(&str, &str); 6] = [
    ("en", "Add the salt. Stir it well. Is it ready? Yes, it is!"),
    ("ja", "塩を入れます。よく混ぜます。できましたか？はい！"),
    ("zh", "加点盐。搅拌均匀。好了吗？好了！"),
    ("ko", "소금을 넣으세요. 잘 저어 주세요. 다 됐어요? 네!"),
    ("vi", "Thêm muối vào. Khuấy đều lên. Xong chưa? Xong rồi!"),
    (
        "es",
        "Añade la sal. Remuévelo bien. ¿Está listo? ¡Sí, ya está!",
    ),
];

/// What was heard. The default is a video where nobody speaks.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Heard {
    /// Whisper's code for it, such as "en".
    pub language: String,
    pub lines: Vec<HeardLine>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct HeardLine {
    /// Where the voice says it, in seconds.
    pub start: f64,
    pub end: f64,
    pub text: String,
    /// In Hz; 0 if unclear.
    pub pitch: f64,
}

/// Hears `video`, writing `voice.wav` and `background.wav` into `job`. What
/// was heard is kept in `lines.json`, so it's only done once. `step` hears what
/// it's at, how far it is, from 0 to 1, and the video's length in seconds.
pub(crate) fn hear(
    home: &Path,
    ffmpeg: &Path,
    job: &Path,
    video: &Path,
    stop: &Stop,
    step: &mut dyn FnMut(&str, f64, f64),
) -> Result<Heard, TransformError> {
    let path = job.join("lines.json");
    if let Some(heard) = read_json(&path) {
        return Ok(heard);
    }
    for model in ["separator.onnx", "whisper.bin"] {
        if !home.join(model).is_file() {
            return Err(
                TransformError::new(format!("No {}", home.join(model).display())).with_cause(
                    "The Dub isn't set up. Install the voice models in Settings → Tools.",
                ),
            );
        }
    }
    let ffmpeg_failed = "ffmpeg couldn't work with the video.";
    let (voice, background) = (job.join("voice.wav"), job.join("background.wav"));
    if !(voice.is_file() && background.is_file()) {
        let audio = job.join("audio.pcm");
        let sound = run(
            Command::new(ffmpeg)
                .args(["-loglevel", "error", "-y", "-i"])
                .arg(video)
                .args(["-vn", "-ac", "2", "-ar", "44100", "-f", "s16le"])
                .arg(&audio),
            ffmpeg,
            ffmpeg_failed,
            stop,
        );
        match sound {
            // The video has no sound at all.
            Err(e) if e.details.contains("does not contain any stream") => {
                return Ok(Heard::default());
            }
            sound => sound?,
        }
        let separator = native("sherpa-onnx-offline-source-separation");
        let one = |piece: &Path, [voice, background]: [&Path; 2]| {
            run(
                Command::new(&separator)
                    .arg(arg("--uvr-model", &home.join("separator.onnx")))
                    .arg("--num-threads=4")
                    .arg(arg("--input-wav", piece))
                    .arg(arg("--output-vocals-wav", voice))
                    .arg(arg("--output-accompaniment-wav", background)),
                &separator,
                "Relay couldn't take the speech out of the music.",
                stop,
            )
        };
        let length = split::seconds(&audio);
        split::split(
            &audio,
            &job.join("split"),
            [&voice, &background],
            one,
            |done| {
                step(
                    "Taking the speech out of the music",
                    done * SPLITTING,
                    length,
                )
            },
        )?;
        let _ = std::fs::remove_file(audio);
    }
    step("Hearing the speech", SPLITTING, split::seconds(&voice));
    // Whisper wants 16 kHz mono.
    let speech = job.join("voice16k.wav");
    run(
        Command::new(ffmpeg)
            .args(["-loglevel", "error", "-y", "-i"])
            .arg(&voice)
            .args(["-ac", "1", "-ar", "16000", "-c:a", "pcm_s16le"])
            .arg(&speech),
        ffmpeg,
        ffmpeg_failed,
        stop,
    )?;
    let whisper = |args: &[&str]| {
        let tool = native("whisper-cli");
        run(
            Command::new(&tool)
                .arg("-m")
                .arg(home.join("whisper.bin"))
                .arg("-f")
                .arg(&speech)
                .args(["-t", "4", "-np", "-ojf", "-of"])
                .arg(job.join("whisper"))
                // Only where someone speaks: over silence or music, Whisper
                // makes lines up, and says one twice.
                .args(["--vad", "-vm"])
                .arg(native("silero-vad.bin"))
                .args(["-vsd", "1000", "-vp", "300"])
                .args(args),
            &tool,
            "Relay couldn't hear the video's speech.",
            stop,
        )?;
        let json = job.join("whisper.json");
        std::fs::read(&json).map_err(|e| disk(&json, e))
    };
    let unread = |json: &[u8]| {
        TransformError::new(String::from_utf8_lossy(json).into_owned())
            .with_cause("Relay couldn't read what Whisper heard.")
    };
    let json = whisper(&["-l", "auto", "-dl"])?;
    let language = lines(&json, &[], 1).ok_or_else(|| unread(&json))?.language;
    // No "(music)" and the like, which would be read out; and each word's
    // exact time, which goes by the model's name and needs -nfa.
    let mut args = vec!["-l", &language, "-sns", "-dtw", "large.v3.turbo", "-nfa"];
    if let Some((_, example)) = EXAMPLES.iter().find(|(l, _)| *l == language) {
        args.extend(["--prompt", example]);
    }
    let json = whisper(&args)?;
    let (samples, rate) = wav::read(&speech).unwrap_or_default();
    let heard = lines(&json, &samples, rate).ok_or_else(|| unread(&json))?;
    write_json(&path, &heard)?;
    let _ = std::fs::remove_file(speech);
    Ok(heard)
}

/// The lines in whisper-cli's full JSON, one a sentence, as two people can
/// share what Whisper takes for one line. Each is timed by the voice itself in
/// `samples`, and has its pitch.
fn lines(json: &[u8], samples: &[i16], rate: u32) -> Option<Heard> {
    #[derive(Deserialize)]
    struct Output {
        result: Result_,
        transcription: Vec<Segment>,
    }
    #[derive(Deserialize)]
    struct Result_ {
        language: String,
    }
    #[derive(Deserialize)]
    struct Segment {
        offsets: Offsets,
        #[serde(default)]
        tokens: Vec<Token>,
    }
    #[derive(Deserialize)]
    struct Token {
        text: String,
        offsets: Offsets,
    }
    #[derive(Deserialize)]
    struct Offsets {
        from: u64,
    }

    /// A line's words, when its first and last are said, and the earliest it
    /// can start.
    struct Said {
        text: String,
        first: f64,
        last: f64,
        from: f64,
    }

    // whisper-cli can write bytes that aren't UTF-8.
    let output: Output = serde_json::from_str(&String::from_utf8_lossy(json)).ok()?;
    let voice = voice(samples, rate);
    let mut said: Vec<Said> = Vec::new();
    for segment in &output.transcription {
        let mut fresh = true;
        for word in segment.tokens.iter().filter(|t| !t.text.starts_with("[_")) {
            let at = (word.offsets.from as f64 / 1000.0 - LAG).max(0.0);
            // A mark's time is the next sound's.
            let spoken = word.text.contains(char::is_alphanumeric);
            match said.last_mut() {
                Some(line)
                    if !(fresh
                        || starts_word(&word.text)
                            && (ends_sentence(&line.text) && !ends_in_title(&line.text)
                                || spoken && paused(&voice, line.last, at))) =>
                {
                    if spoken && !line.text.contains(char::is_alphanumeric) {
                        line.first = at;
                    }
                    if spoken {
                        line.last = at.max(line.first);
                    }
                    line.text.push_str(&word.text);
                }
                _ => said.push(Said {
                    text: word.text.clone(),
                    first: at,
                    last: at,
                    from: if fresh {
                        segment.offsets.from as f64 / 1000.0
                    } else {
                        f64::INFINITY
                    },
                }),
            }
            fresh = false;
        }
    }
    // Just punctuation, or a sound written as a symbol.
    said.retain(|line| line.text.contains(char::is_alphanumeric));

    let mut starts: Vec<f64> = Vec::with_capacity(said.len());
    for (i, line) in said.iter().enumerate() {
        // After the last word of the line before, or a moment into it.
        let (before, quiet) = i.checked_sub(1).map_or((0.0, 0.0), |b| {
            let (from, last) = (starts[b], said[b].last);
            let end = spoken(&voice, from, last, f64::INFINITY).map_or(from, |s| s.1);
            (last.max(from + 0.1), end)
        });
        let mut start = onset(&voice, line.first, before).unwrap_or_else(|| line.first.max(before));
        // Whisper can time a segment's first words late: it starts with the
        // voice just before them that the line before doesn't have.
        while let Some(&(from, to)) = voice.iter().rfind(|v| v.1 <= start)
            && from >= quiet.max(line.from - LATER)
            && start - to < NEAR
        {
            start = from;
        }
        starts.push(start);
    }
    let mut lines = Vec::with_capacity(said.len());
    for (i, line) in said.iter().enumerate() {
        let next = starts.get(i + 1).copied().unwrap_or(f64::INFINITY);
        // Whisper made it up: nobody speaks there.
        let Some(heard) = spoken(&voice, starts[i], line.last, next) else {
            continue;
        };
        let (start, end) = without_breath(samples, rate, heard, (line.first, line.last));
        let at = |t: f64| ((t * f64::from(rate)) as usize).min(samples.len());
        lines.push(HeardLine {
            start,
            end,
            text: line.text.trim().to_owned(),
            pitch: pitch(&samples[at(start)..at(end)], rate),
        });
    }
    Some(Heard {
        language: output.result.language,
        lines,
    })
}

/// Whether `token` starts a word: it's not the rest of one, nor punctuation
/// that ends one.
fn starts_word(token: &str) -> bool {
    token.starts_with(|c: char| c.is_whitespace() || !c.is_ascii())
        && token
            .trim_start()
            .starts_with(|c| !".,?!:;)…。、？！，：；”’)」』）".contains(c))
}

pub(crate) fn ends_sentence(text: &str) -> bool {
    text.trim_end_matches(|c: char| c.is_whitespace() || "\"'”’)」』".contains(c))
        .ends_with(['.', '?', '!', '…', '。', '？', '！', '។'])
}

/// Such as "Mrs.", whose name is still to come.
fn ends_in_title(text: &str) -> bool {
    ["Mr.", "Mrs.", "Ms.", "Dr.", "St."]
        .iter()
        .any(|title| text.ends_with(title))
}

/// Whether the voice pauses between a word at `last` and the next at `at`.
fn paused(voice: &[(f64, f64)], last: f64, at: f64) -> bool {
    onset(voice, at, last).is_some_and(|start| {
        let quiet = voice.iter().rfind(|v| v.0 < start).map_or(0.0, |v| v.1);
        // The last word was said before the quiet, not after it.
        start - quiet >= PAUSE && (last - quiet).max(0.0) < start - last
    })
}

/// Where the voice starts on the word Whisper puts `at`, if it starts there
/// rather than going on from `before`, when the last one was said.
fn onset(voice: &[(f64, f64)], at: f64, before: f64) -> Option<f64> {
    voice
        .iter()
        .map(|v| v.0)
        .filter(|&s| s >= before && (at - EARLIER..=at + LATER).contains(&s))
        .min_by(|a, b| (a - at).abs().total_cmp(&(b - at).abs()))
}

/// When the voice says a line that starts at `start`, with its last word at
/// `last`, before the `next` line. `None` if it's never heard.
fn spoken(voice: &[(f64, f64)], start: f64, last: f64, next: f64) -> Option<(f64, f64)> {
    let mut said: Option<(f64, f64)> = None;
    for &(from, to) in voice.iter().filter(|v| v.1 > start && v.0 < next) {
        // On through the last word, and what follows it closely.
        let near = match said {
            Some((_, end)) => from <= last + LATER || from - end < 0.3,
            None => from <= last + NEAR,
        };
        if !near {
            break;
        }
        let first = said.map_or(from.max(start), |s| s.0);
        said = Some((first, to.min(next)));
    }
    said
}

/// Where a line is `heard`, less the breath drawn before its `first` word or
/// after its `last`, which can be someone else's: it's far quieter than them.
fn without_breath(
    samples: &[i16],
    rate: u32,
    heard: (f64, f64),
    (first, last): (f64, f64),
) -> (f64, f64) {
    let at = |t: f64| ((t * f64::from(rate)) as usize).min(samples.len());
    let levels = levels(&samples[at(heard.0)..at(heard.1)], rate);
    let least = levels.iter().copied().fold(0.0, f64::max) * WORDS;
    let time = |frame: usize| heard.0 + frame as f64 / f64::from(FRAMES_PER_SECOND);
    let (Some(from), Some(to)) = (
        levels.iter().position(|&l| l > least),
        levels.iter().rposition(|&l| l > least),
    ) else {
        return heard;
    };
    (
        heard.0.max(time(from).min(first)),
        heard.1.min(time(to + 1).max(last + 0.1)),
    )
}

/// Which 20 ms frames of `samples` are louder than `least`.
fn loud(samples: &[i16], rate: u32, least: f64) -> Vec<bool> {
    levels(samples, rate).iter().map(|&l| l > least).collect()
}

pub(crate) fn levels(samples: &[i16], rate: u32) -> Vec<f64> {
    samples
        .chunks((rate / FRAMES_PER_SECOND).max(1) as usize)
        .map(|f| {
            let power = f
                .iter()
                .map(|&s| (f64::from(s) / 32768.0).powi(2))
                .sum::<f64>();
            (power / f.len() as f64).sqrt()
        })
        .collect()
}

/// The stretches of sound in `loud`, as frames: the first, and the one after
/// the last. Quiet for less than `gap` frames doesn't end one; with fewer
/// than `least` loud frames it's a breath or a click, not speech.
fn stretches(loud: &[bool], gap: usize, least: usize) -> Vec<(usize, usize)> {
    let mut found: Vec<(usize, usize, usize)> = Vec::new();
    for i in (0..loud.len()).filter(|&i| loud[i]) {
        match found.last_mut() {
            Some((_, end, count)) if i - *end < gap => (*end, *count) = (i + 1, *count + 1),
            _ => found.push((i, i + 1, 1)),
        }
    }
    found.retain(|s| s.2 >= least);
    found.into_iter().map(|(from, to, _)| (from, to)).collect()
}

/// Where the video's voice is heard, in seconds: every stretch of sound with
/// 0.15 s of quiet either side, by how loud this video's speech is.
pub(crate) fn voice(samples: &[i16], rate: u32) -> Vec<(f64, f64)> {
    let levels = levels(samples, rate);
    let mut sorted = levels.clone();
    sorted.sort_by(f64::total_cmp);
    let loudest = sorted.get(sorted.len() * 99 / 100).copied().unwrap_or(0.0);
    // 26 dB under it.
    let least = (loudest * 0.05).min(LOUD);
    let loud: Vec<bool> = levels.iter().map(|&l| l > least).collect();
    let fps = f64::from(FRAMES_PER_SECOND);
    stretches(&loud, 8, 4)
        .into_iter()
        .map(|(from, to)| (from as f64 / fps, to as f64 / fps))
        .collect()
}

/// `start` to `end` narrowed to where the voice is heard, or as it was if
/// it's nowhere. The model often starts a take with half a second of silence.
pub(crate) fn audible(samples: &[i16], rate: u32, start: f64, end: f64) -> (f64, f64) {
    let at = |t: f64| ((t * f64::from(rate)) as usize).min(samples.len());
    let loud = loud(&samples[at(start)..at(end)], rate, LOUD);
    // Sounds less than 0.3 s apart are one stretch of speech.
    let speech = stretches(&loud, 16, 8);
    match (speech.first(), speech.last()) {
        (Some((first, _)), Some((_, last))) => {
            let fps = f64::from(FRAMES_PER_SECOND);
            (start + *first as f64 / fps, start + *last as f64 / fps)
        }
        _ => (start, end),
    }
}

/// The voice's median pitch in Hz, by autocorrelation over 40 ms frames; 0
/// if no frame is clearly voiced.
fn pitch(samples: &[i16], rate: u32) -> f64 {
    let rate = rate as usize;
    let (size, low, high) = (rate / 25, rate / 400, rate / 70);
    if size == 0 || samples.len() < size {
        return 0.0;
    }
    let mut found: Vec<f64> = samples
        .chunks_exact(size)
        .filter_map(|frame| {
            let mean = frame.iter().map(|&s| f64::from(s)).sum::<f64>() / size as f64;
            let frame: Vec<f64> = frame
                .iter()
                .map(|&s| (f64::from(s) - mean) / 32768.0)
                .collect();
            let energy: f64 = frame.iter().map(|s| s * s).sum();
            if (energy / size as f64).sqrt() < 0.02 {
                return None;
            }
            let at =
                |lag: usize| -> f64 { (0..size - lag).map(|i| frame[i] * frame[i + lag]).sum() };
            let lag = (low..high).max_by(|&a, &b| at(a).total_cmp(&at(b)))?;
            (at(lag) > 0.3 * energy).then(|| rate as f64 / lag as f64)
        })
        .collect();
    if found.is_empty() {
        return 0.0;
    }
    found.sort_by(f64::total_cmp);
    found[found.len() / 2]
}

/// The video's own captions as plain text, one cue a line, `>>` kept as it
/// marks a new speaker. Fetch saves them beside the video as
/// `<id>.<language>.srt`; a creator's own beat YouTube's automatic `-orig`.
pub(crate) fn captions(video: &Path) -> String {
    let (Some(folder), Some(stem)) = (video.parent(), video.file_stem()) else {
        return String::new();
    };
    let prefix = format!("{}.", stem.to_string_lossy());
    let mut found: Vec<_> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(&prefix) && name.ends_with(".srt"))
        .collect();
    found.sort_by_key(|name| name.contains("-orig"));
    found
        .first()
        .and_then(|name| std::fs::read_to_string(folder.join(name)).ok())
        .map(|srt| srt_text(&srt))
        .unwrap_or_default()
}

fn srt_text(srt: &str) -> String {
    let srt = srt.replace("\r\n", "\n");
    let mut cues = Vec::new();
    for block in srt.split("\n\n") {
        // A number, a time, then the words.
        let words: Vec<&str> = block
            .lines()
            .skip(2)
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        let mut cue = words.join(" ");
        for sound in [
            "[music]",
            "[Music]",
            "[applause]",
            "[Applause]",
            "[laughter]",
            "[Laughter]",
        ] {
            cue = cue.replace(sound, "");
        }
        let cue = cue.split_whitespace().collect::<Vec<_>>().join(" ");
        if !cue.is_empty() && cue != ">>" {
            cues.push(cue);
        }
    }
    cues.join("\n")
}

/// `--name=path`, as sherpa-onnx takes its options.
fn arg(name: &str, path: &Path) -> std::ffi::OsString {
    let mut arg = std::ffi::OsString::from(format!("{name}="));
    arg.push(path);
    arg
}

/// Runs `command`, a tool at `tool`, until it's done or `stop` turns true. If
/// it fails, `cause` with what it said.
pub(crate) fn run(
    command: &mut Command,
    tool: &Path,
    cause: &str,
    stop: &Stop,
) -> Result<(), TransformError> {
    let missing = |e: std::io::Error| {
        TransformError::new(format!("{}: {e}", tool.display())).with_cause(
            if tool.ends_with("ffmpeg") {
                "ffmpeg isn't installed. Install it from Settings → Tools.".to_owned()
            } else {
                format!("{} is missing from Relay. Reinstall Relay.", tool.display())
            },
        )
    };
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(missing)?;
    let mut stderr = child.stderr.take().expect("stderr is piped");
    let said = std::thread::spawn(move || {
        let mut said = Vec::new();
        let _ = stderr.read_to_end(&mut said);
        said
    });
    let status = loop {
        if let Some(status) = child.try_wait().map_err(missing)? {
            break status;
        }
        if stop.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(TransformError::new("cancelled"));
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    if status.success() {
        return Ok(());
    }
    let said = said.join().unwrap_or_default();
    let said = String::from_utf8_lossy(&said);
    let lines: Vec<&str> = said.lines().collect();
    let last = lines[lines.len().saturating_sub(40)..].join("\n");
    Err(
        TransformError::new(format!("{} exited with {status}\n{last}", tool.display()))
            .with_cause(cause),
    )
}

/// What `video` shows as `line` starts, halfway and as it ends, side by side in
/// a small JPEG: plenty to see whose lips move and to read its subtitles.
/// `None` if there's no picture there.
pub(crate) fn pictures(
    ffmpeg: &Path,
    job: &Path,
    video: &Path,
    line: &HeardLine,
    stop: &Stop,
) -> Option<Vec<u8>> {
    let file = job.join("pictures.jpg");
    let _ = std::fs::remove_file(&file);
    let mut command = Command::new(ffmpeg);
    command.args(["-loglevel", "error", "-y"]);
    for part in [0.12, 0.5, 0.88] {
        let at = line.start + part * (line.end - line.start);
        command.args(["-ss", &format!("{at:.2}"), "-i"]).arg(video);
    }
    let small = "scale='if(gt(iw,ih),480,270)':-2";
    command
        .arg("-filter_complex")
        .arg(format!(
            "[0:v]{small}[a];[1:v]{small}[b];[2:v]{small}[c];[a][b][c]hstack=3"
        ))
        .args(["-frames:v", "1", "-q:v", "4"])
        .arg(&file);
    run(&mut command, ffmpeg, "", stop).ok()?;
    std::fs::read(&file).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelling_ends_a_tool_at_once() {
        let stop = Stop::default();
        let started = std::time::Instant::now();
        std::thread::scope(|s| {
            let working = s.spawn(|| {
                run(
                    Command::new("sleep").arg("30"),
                    Path::new("sleep"),
                    "",
                    &stop,
                )
            });
            std::thread::sleep(Duration::from_millis(200));
            stop.store(true, Ordering::Relaxed);
            assert!(working.join().unwrap().is_err());
        });
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    /// 16 kHz sound with a 200 Hz voice `heard` at these times, in seconds.
    fn sound(heard: &[(f64, f64)]) -> Vec<i16> {
        let seconds = heard.last().map_or(1.0, |h| h.1 + 1.0);
        (0..(seconds * 16000.0) as usize)
            .map(|i| i as f64 / 16000.0)
            .map(|t| match heard.iter().any(|h| (h.0..h.1).contains(&t)) {
                true => (8000.0 * (t * 200.0 * std::f64::consts::TAU).sin()) as i16,
                false => 0,
            })
            .collect()
    }

    /// The lines in what Whisper wrote, as segments of (start, words and when
    /// Whisper says each was said), over a voice `heard` at these times.
    fn lines_of(
        heard: &[(f64, f64)],
        segments: &[(f64, &[(&str, f64)])],
    ) -> Vec<(f64, f64, String)> {
        let offsets = |t: f64| serde_json::json!({"from": (t * 1000.0).round() as u64});
        let segments: Vec<_> =
            segments
                .iter()
                .map(|(from, words)| {
                    let mut tokens =
                        vec![serde_json::json!({"text": "[_BEG_]", "offsets": offsets(*from)})];
                    tokens.extend(words.iter().map(
                        |(text, at)| serde_json::json!({"text": text, "offsets": offsets(*at)}),
                    ));
                    serde_json::json!({"offsets": offsets(*from), "tokens": tokens})
                })
                .collect();
        let json = serde_json::json!({"result": {"language": "en"}, "transcription": segments});
        let heard = lines(json.to_string().as_bytes(), &sound(heard), 16000).unwrap();
        assert_eq!(heard.language, "en");
        let round = |t: f64| (t * 100.0).round() / 100.0;
        heard
            .lines
            .into_iter()
            .map(|l| (round(l.start), round(l.end), l.text))
            .collect()
    }

    fn line(start: f64, end: f64, text: &str) -> (f64, f64, String) {
        (start, end, text.to_owned())
    }

    #[test]
    fn each_sentence_is_a_line_timed_by_the_voice() {
        // Two people, in what Whisper took for one line.
        let said = lines_of(
            &[(14.5, 14.84), (15.54, 16.8)],
            &[(
                14.4,
                &[
                    (" Fine", 14.7),
                    (".", 15.5),
                    (" You", 15.7),
                    (" can", 15.9),
                    (" stay", 16.2),
                    (".", 16.9),
                ],
            )],
        );
        assert_eq!(
            said,
            [
                line(14.5, 14.84, "Fine."),
                line(15.54, 16.8, "You can stay.")
            ]
        );
        // No pause between them: parted at the word. A title ends nothing.
        let said = lines_of(
            &[(1.0, 4.0)],
            &[(
                0.9,
                &[
                    (" I", 1.15),
                    (" saw", 1.3),
                    (" Mrs", 1.6),
                    (".", 1.7),
                    (" Whitford", 1.8),
                    (".", 2.4),
                    (" Who", 2.65),
                    ("?", 2.9),
                ],
            )],
        );
        assert_eq!(
            said,
            [
                line(1.0, 2.5, "I saw Mrs. Whitford."),
                line(2.5, 4.0, "Who?")
            ]
        );
        assert_eq!(
            lines(
                b"{\"result\": {\"language\": \"en\"}, \"transcription\": []}",
                &[],
                1
            ),
            Some(Heard {
                language: "en".into(),
                lines: vec![]
            })
        );
    }

    #[test]
    fn a_long_pause_parts_a_line_without_losing_a_word() {
        // The silence before the first word isn't a pause after it.
        let said = lines_of(
            &[(1.6, 2.5), (3.4, 4.0)],
            &[(
                0.0,
                &[(" I", 1.67), (" want", 1.9), (" her", 2.2), (" home", 3.6)],
            )],
        );
        assert_eq!(said, [line(1.6, 2.5, "I want her"), line(3.4, 4.0, "home")]);
    }

    #[test]
    fn whispers_slips_in_time_are_put_right() {
        // The first word is timed a second late, but not the segment.
        let said = lines_of(
            &[(1.0, 1.6), (2.6, 2.9), (3.1, 4.8)],
            &[
                (0.9, &[("あっ", 1.3), ("!", 2.9)]),
                (2.5, &[("すみません", 3.25), ("、部長", 3.7), ("。", 4.9)]),
            ],
        );
        assert_eq!(
            said,
            [
                line(1.0, 1.6, "あっ!"),
                line(2.6, 4.8, "すみません、部長。")
            ]
        );
        // A sigh long before the line isn't part of it, nor one after it,
        // whatever time the full stop has.
        let said = lines_of(
            &[(3.7, 4.2), (9.2, 10.0), (12.0, 12.3)],
            &[(3.6, &[("あのね", 9.35), ("、ミカ", 9.7), ("。", 12.2)])],
        );
        assert_eq!(said, [line(9.2, 10.0, "あのね、ミカ。")]);
        // The last word of one line isn't the first of the next.
        let said = lines_of(
            &[(1.0, 2.9), (3.1, 3.36), (3.7, 5.0)],
            &[
                (
                    0.9,
                    &[(" Now", 1.15), (" it's", 2.5), (" gone", 3.13), (".", 3.6)],
                ),
                (3.0, &[(" I", 3.8), (" didn't", 4.0), (".", 5.0)]),
            ],
        );
        assert_eq!(
            said,
            [
                line(1.0, 3.36, "Now it's gone."),
                line(3.7, 5.0, "I didn't.")
            ]
        );
    }

    #[test]
    fn a_line_nobody_says_is_dropped() {
        let said = lines_of(
            &[(1.0, 2.0)],
            &[
                (0.9, &[(" Hello", 1.15), (".", 2.0)]),
                (5.0, &[(" Thanks", 5.2), (" for", 5.4), (" watching", 5.6)]),
                (8.0, &[(" ♪", 8.1)]),
            ],
        );
        assert_eq!(said, [line(1.0, 2.0, "Hello.")]);
    }

    #[test]
    fn a_breath_is_no_part_of_a_line() {
        let mut samples = sound(&[(1.0, 2.0)]);
        // Someone draws breath before it and after it.
        for (i, breath) in sound(&[(0.6, 0.95), (2.1, 2.6)]).iter().enumerate() {
            samples.resize(samples.len().max(i + 1), 0);
            samples[i] += breath / 10;
        }
        let heard = (0.6, 2.6);
        let (start, end) = without_breath(&samples, 16000, heard, (1.1, 1.7));
        assert!((start - 1.0).abs() < 0.03, "{start}");
        assert!((end - 2.0).abs() < 0.03, "{end}");
        // A whispered word is one all the same.
        let (start, end) = without_breath(&samples, 16000, heard, (0.7, 2.3));
        assert_eq!((start, end), (0.7, 2.4));
    }

    #[test]
    fn a_quiet_video_is_heard_too() {
        let loud = sound(&[(1.0, 2.0)]);
        let quiet: Vec<i16> = loud.iter().map(|s| s / 40).collect();
        assert_eq!(voice(&quiet, 16000), voice(&loud, 16000));
        assert_eq!(voice(&quiet, 16000), [(1.0, 2.0)]);
        assert!((pitch(&loud, 16000) - 200.0).abs() < 5.0);
    }

    #[test]
    fn a_line_is_narrowed_to_where_the_voice_is_heard() {
        // Silence, then a second of tone from 1 s.
        let mut samples = vec![0i16; 16000];
        samples.extend((0..16000).map(|i| if i % 40 < 20 { 8000 } else { -8000 }));
        samples.extend(vec![0i16; 16000]);
        let (start, end) = audible(&samples, 16000, 0.03, 2.9);
        assert!(
            (start - 1.0).abs() < 0.03 && (end - 2.0).abs() < 0.03,
            "{start} {end}"
        );
        // Clicks before it, 0.06 s and 0.02 s, are ignored.
        samples[3200..4160].fill(8000);
        samples[6400..6720].fill(8000);
        assert_eq!(audible(&samples, 16000, 0.03, 2.9), (start, end));
        assert_eq!(audible(&vec![0; 16000], 16000, 0.2, 0.8), (0.2, 0.8));
    }

    #[test]
    fn captions_keep_the_words_and_speaker_changes() {
        let srt = "1\r\n00:00:01,309 --> 00:00:03,480\r\n[music]\r\n\r\n\
                   2\r\n00:00:01,640 --> 00:00:05,440\r\n>> I want her home by 10:00.\r\n\r\n\
                   3\r\n00:00:14,500 --> 00:00:17,440\r\n>> Fine. You can stay [music] out till\r\n11:00.\r\n";
        assert_eq!(
            srt_text(srt),
            ">> I want her home by 10:00.\n>> Fine. You can stay out till 11:00."
        );
    }

    #[test]
    fn the_creators_captions_beat_automatic_ones() {
        let dir = tempfile::tempdir().unwrap();
        let video = dir.path().join("abc.mp4");
        assert_eq!(captions(&video), "");
        std::fs::write(dir.path().join("abc.en-orig.srt"), "1\n0 --> 1\nauto\n").unwrap();
        assert_eq!(captions(&video), "auto");
        std::fs::write(dir.path().join("abc.en.srt"), "1\n0 --> 1\nown\n").unwrap();
        std::fs::write(dir.path().join("other.en.srt"), "1\n0 --> 1\nnot this\n").unwrap();
        assert_eq!(captions(&video), "own");
    }
}
