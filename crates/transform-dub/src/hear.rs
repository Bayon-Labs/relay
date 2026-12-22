//! Hearing: the speech split from the music, and each line written down with
//! its timing and pitch. Also the video's own captions, when Fetch saved any.

use std::path::Path;
use std::process::Command;

use serde::{Deserialize, Serialize};
use vidpipe_core::TransformError;
use vidpipe_engine_voxpocket::native;

use crate::{disk, read_json, write_json};

/// Lines shorter than this are a cough or a breath, not words.
const SHORTEST_LINE: f64 = 0.3;

/// What was heard.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Heard {
    /// Whisper's code for it, such as "en".
    pub language: String,
    pub lines: Vec<HeardLine>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct HeardLine {
    /// From its first word to its last, in seconds.
    pub start: f64,
    pub end: f64,
    pub text: String,
    /// In Hz; 0 if unclear.
    pub pitch: f64,
}

/// Hears `video`, writing `voice.wav` and `background.wav` into `job`. Kept
/// in `heard.json`, so it's only done once.
pub(crate) fn hear(
    home: &Path,
    ffmpeg: &Path,
    job: &Path,
    video: &Path,
) -> Result<Heard, TransformError> {
    let path = job.join("heard.json");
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
    let audio = job.join("audio.wav");
    let ffmpeg_failed = "ffmpeg couldn't work with the video.";
    run(
        Command::new(ffmpeg)
            .args(["-loglevel", "error", "-y", "-i"])
            .arg(video)
            .args(["-vn", "-ac", "2", "-ar", "44100"])
            .arg(&audio),
        ffmpeg,
        ffmpeg_failed,
    )?;
    let separator = native("sherpa-onnx-offline-source-separation");
    run(
        Command::new(&separator)
            .arg(arg("--uvr-model", &home.join("separator.onnx")))
            .arg("--num-threads=4")
            .arg(arg("--input-wav", &audio))
            .arg(arg("--output-vocals-wav", &job.join("voice.wav")))
            .arg(arg(
                "--output-accompaniment-wav",
                &job.join("background.wav"),
            )),
        &separator,
        "Relay couldn't take the speech out of the music.",
    )?;
    // Whisper wants 16 kHz mono.
    let speech = job.join("voice16k.wav");
    run(
        Command::new(ffmpeg)
            .args(["-loglevel", "error", "-y", "-i"])
            .arg(job.join("voice.wav"))
            .args(["-ac", "1", "-ar", "16000", "-c:a", "pcm_s16le"])
            .arg(&speech),
        ffmpeg,
        ffmpeg_failed,
    )?;
    let whisper = native("whisper-cli");
    run(
        Command::new(&whisper)
            .arg("-m")
            .arg(home.join("whisper.bin"))
            .arg("-f")
            .arg(&speech)
            .args(["-l", "auto", "-t", "4", "-np", "-ojf", "-of"])
            .arg(job.join("whisper")),
        &whisper,
        "Relay couldn't hear the video's speech.",
    )?;
    let json =
        std::fs::read(job.join("whisper.json")).map_err(|e| disk(&job.join("whisper.json"), e))?;
    let (samples, rate) = read_wav(&speech).unwrap_or_default();
    let heard = lines(&json, &samples, rate).ok_or_else(|| {
        TransformError::new(String::from_utf8_lossy(&json).into_owned())
            .with_cause("Relay couldn't read what Whisper heard.")
    })?;
    write_json(&path, &heard)?;
    Ok(heard)
}

/// The lines in whisper-cli's full JSON, each timed from its first word to
/// its last, with its pitch measured in `samples`.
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
        text: String,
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
        to: u64,
    }

    // whisper-cli escapes bytes that aren't UTF-8, such as half a character.
    let output: Output = serde_json::from_str(&String::from_utf8_lossy(json)).ok()?;
    let lines = output
        .transcription
        .into_iter()
        .filter_map(|segment| {
            let words: Vec<&Token> = segment
                .tokens
                .iter()
                .filter(|t| !t.text.starts_with("[_") && !t.text.trim().is_empty())
                .collect();
            let (from, to) = match (words.first(), words.last()) {
                (Some(first), Some(last)) => (first.offsets.from, last.offsets.to),
                _ => (segment.offsets.from, segment.offsets.to),
            };
            let (start, end) = (from as f64 / 1000.0, to as f64 / 1000.0);
            let text = segment.text.trim().to_owned();
            (!text.is_empty() && end - start >= SHORTEST_LINE).then(|| {
                let (start, end) = audible(samples, rate, start, end);
                let at = |t: f64| ((t * f64::from(rate)) as usize).min(samples.len());
                HeardLine {
                    start,
                    end,
                    text,
                    pitch: pitch(&samples[at(start)..at(end)], rate),
                }
            })
        })
        .collect();
    Some(Heard {
        language: output.result.language,
        lines,
    })
}

/// `start` to `end` narrowed to where the voice is heard. Whisper's times can
/// be a second out, but this is the speech alone, so silence is silence. A
/// stretch loud for under 0.16 s in all, a breath or a click, isn't speech.
pub(crate) fn audible(samples: &[i16], rate: u32, start: f64, end: f64) -> (f64, f64) {
    // 20 ms frames; sounds less than 0.3 s apart are one stretch of speech.
    let frame = (rate / 50).max(1) as usize;
    let (gap, least) = (15, 8);
    let at = |t: f64| ((t * f64::from(rate)) as usize).min(samples.len());
    let loud: Vec<bool> = samples[at(start)..at(end)]
        .chunks(frame)
        .map(|f| {
            let power = f
                .iter()
                .map(|&s| (f64::from(s) / 32768.0).powi(2))
                .sum::<f64>();
            (power / f.len() as f64).sqrt() > 0.015
        })
        .collect();
    // Each stretch: its first and last loud frame, and how many are loud.
    let mut stretches: Vec<(usize, usize, usize)> = Vec::new();
    for i in (0..loud.len()).filter(|&i| loud[i]) {
        match stretches.last_mut() {
            Some((_, last, count)) if i - *last <= gap => (*last, *count) = (i, *count + 1),
            _ => stretches.push((i, i, 1)),
        }
    }
    let speech: Vec<_> = stretches.iter().filter(|s| s.2 >= least).collect();
    match (speech.first(), speech.last()) {
        (Some((first, _, _)), Some((_, last, _))) => {
            let seconds = frame as f64 / f64::from(rate);
            (
                start + *first as f64 * seconds,
                start + (last + 1) as f64 * seconds,
            )
        }
        // Nothing clearly spoken: trust Whisper.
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

/// A 16-bit PCM WAV's samples (all channels, interleaved) and rate.
pub(crate) fn read_wav(path: &Path) -> Option<(Vec<i16>, u32)> {
    let bytes = std::fs::read(path).ok()?;
    if bytes.get(..4)? != b"RIFF" || bytes.get(8..12)? != b"WAVE" {
        return None;
    }
    let (mut at, mut rate) = (12, None);
    while at + 8 <= bytes.len() {
        let size = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().ok()?) as usize;
        let body = bytes.get(at + 8..(at + 8 + size).min(bytes.len()))?;
        match &bytes[at..at + 4] {
            b"fmt " => {
                let bits = u16::from_le_bytes(body.get(14..16)?.try_into().ok()?);
                if u16::from_le_bytes(body.get(..2)?.try_into().ok()?) != 1 || bits != 16 {
                    return None;
                }
                rate = Some(u32::from_le_bytes(body.get(4..8)?.try_into().ok()?));
            }
            b"data" => {
                let samples = body
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|b| i16::from_le_bytes(*b));
                return Some((samples.collect(), rate?));
            }
            _ => {}
        }
        // Chunks are padded to an even length.
        at += 8 + size + size % 2;
    }
    None
}

/// `--name=path`, as sherpa-onnx takes its options.
fn arg(name: &str, path: &Path) -> std::ffi::OsString {
    let mut arg = std::ffi::OsString::from(format!("{name}="));
    arg.push(path);
    arg
}

/// Runs `command`, a tool at `tool`; if it fails, `cause` with what it said.
pub(crate) fn run(command: &mut Command, tool: &Path, cause: &str) -> Result<(), TransformError> {
    let output = command.output().map_err(|e| {
        TransformError::new(format!("{}: {e}", tool.display())).with_cause(
            if tool.ends_with("ffmpeg") {
                "ffmpeg isn't installed. Install it from Settings → Tools.".to_owned()
            } else {
                format!("{} is missing from Relay. Reinstall Relay.", tool.display())
            },
        )
    })?;
    if output.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&output.stderr);
    let lines: Vec<&str> = said.lines().collect();
    let last = lines[lines.len().saturating_sub(40)..].join("\n");
    Err(TransformError::new(format!(
        "{} exited with {}\n{last}",
        tool.display(),
        output.status
    ))
    .with_cause(cause))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_timed_by_their_words_and_short_ones_dropped() {
        let json = r#"{"result": {"language": "en"}, "transcription": [
            {"text": " Hello there.", "offsets": {"from": 0, "to": 3000}, "tokens": [
                {"text": "[_BEG_]", "offsets": {"from": 0, "to": 0}},
                {"text": " Hello", "offsets": {"from": 1200, "to": 1500}},
                {"text": " there.", "offsets": {"from": 1500, "to": 2100}},
                {"text": "[_TT_150]", "offsets": {"from": 3000, "to": 3000}}]},
            {"text": " Hm.", "offsets": {"from": 4000, "to": 4100}, "tokens": []},
            {"text": " ", "offsets": {"from": 5000, "to": 9000}, "tokens": []}]}"#;
        // A 200 Hz tone at 16 kHz, loud enough to count as voiced.
        let tone: Vec<i16> = (0..16000 * 3)
            .map(|i| (8000.0 * (i as f64 * 200.0 * std::f64::consts::TAU / 16000.0).sin()) as i16)
            .collect();
        let heard = lines(json.as_bytes(), &tone, 16000).unwrap();
        assert_eq!(heard.language, "en");
        assert_eq!(heard.lines.len(), 1);
        let line = &heard.lines[0];
        assert_eq!(
            (line.start, line.end, line.text.as_str()),
            (1.2, 2.1, "Hello there.")
        );
        assert!((line.pitch - 200.0).abs() < 5.0, "{}", line.pitch);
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

    #[test]
    fn wavs_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.wav");
        let mut wav =
            b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\x3e\0\0\0\x7d\0\0\x02\0\x10\0"
                .to_vec();
        wav.extend(b"data\x04\0\0\0\x01\0\xff\xff");
        std::fs::write(&path, wav).unwrap();
        assert_eq!(read_wav(&path), Some((vec![1, -1], 16000)));
        std::fs::write(&path, b"not a wav").unwrap();
        assert_eq!(read_wav(&path), None);
    }
}
