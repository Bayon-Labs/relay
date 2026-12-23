//! Splitting the speech from the music a few seconds at a time. The splitter
//! holds as much of the sound as it's given, up to 30 s, at 1 GB for each 6 s.

use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use vidpipe_core::TransformError;

use crate::{disk, wav};

pub(crate) const RATE: u32 = 44_100;
/// Bytes of one moment of sound: 16 bits left, 16 right.
const FRAME: usize = 4;
/// How many frames are split at once, and how many of its neighbours' a piece
/// has at either end, where the splitter is unsure: 5.2 s and 0.25 s. All of
/// it fits one of the blocks the model works in, 253,440 frames.
const PIECE: usize = 229_320;
const MARGIN: usize = 11_025;
/// How long a piece takes to fade into the next.
const FADE: usize = 4_410;

/// Splits `audio`, bare samples, into a `voice` and a `background` WAV. `one`
/// does so for a piece, and `done` hears how much is, from 0 to 1. Pieces are
/// kept in `folder` until they're all there, so it goes on where it stopped.
pub(crate) fn split(
    audio: &Path,
    folder: &Path,
    [voice, background]: [&Path; 2],
    one: impl Fn(&Path, [&Path; 2]) -> Result<(), TransformError>,
    mut done: impl FnMut(f64),
) -> Result<(), TransformError> {
    let unread = |e| disk(audio, e);
    let mut sound = File::open(audio).map_err(unread)?;
    let frames = sound.metadata().map_err(unread)?.len() as usize / FRAME;
    // Less than a margin at the end is in the piece before it.
    let pieces = frames.saturating_sub(MARGIN).div_ceil(PIECE).max(1);
    std::fs::create_dir_all(folder).map_err(|e| disk(folder, e))?;
    let files =
        |k: usize| ["voice", "background"].map(|part| folder.join(format!("{k}.{part}.wav")));
    for k in 0..pieces {
        done(k as f64 / pieces as f64);
        let whole = files(k);
        if whole.iter().all(|file| file.is_file()) {
            continue;
        }
        let (from, to) = (first(k), ((k + 1) * PIECE + MARGIN).min(frames));
        let size = (to - from) * FRAME;
        let mut piece = wav::header(size, 2, RATE);
        let header = piece.len();
        piece.resize(header + size, 0);
        sound
            .seek(SeekFrom::Start((from * FRAME) as u64))
            .and_then(|_| sound.read_exact(&mut piece[header..]))
            .map_err(unread)?;
        let input = folder.join("piece.wav");
        std::fs::write(&input, piece).map_err(|e| disk(&input, e))?;
        // Named once they're whole.
        let half = whole.clone().map(|file| file.with_extension("half.wav"));
        one(&input, [&half[0], &half[1]])?;
        for (half, whole) in half.iter().zip(&whole) {
            std::fs::rename(half, whole).map_err(|e| disk(whole, e))?;
        }
    }
    for (part, out) in [voice, background].into_iter().enumerate() {
        let pieces: Vec<PathBuf> = (0..pieces).map(|k| files(k)[part].clone()).collect();
        let half = out.with_extension("half.wav");
        join(&pieces, frames, &half)
            .and_then(|()| std::fs::rename(&half, out))
            .map_err(|e| disk(out, e))?;
    }
    let _ = std::fs::remove_dir_all(folder);
    Ok(())
}

/// How long the stereo sound in `file` is, bare samples or a WAV.
pub(crate) fn seconds(file: &Path) -> f64 {
    let bytes = std::fs::metadata(file).map_or(0, |f| f.len());
    bytes as f64 / (FRAME as f64 * f64::from(RATE))
}

/// The first frame of piece `k`.
fn first(k: usize) -> usize {
    (k * PIECE).saturating_sub(MARGIN)
}

/// Joins `pieces` into the one WAV of so many `frames` they were cut from.
fn join(pieces: &[PathBuf], frames: usize, out: &Path) -> std::io::Result<()> {
    let mut out = BufWriter::new(File::create(out)?);
    out.write_all(&wav::header(frames * FRAME, 2, RATE))?;
    // The piece before, where this one fades in.
    let mut before: Vec<i16> = Vec::new();
    for (k, file) in pieces.iter().enumerate() {
        let (piece, 2, RATE) = wav::read_all(file).unwrap_or_default() else {
            let cause = format!("{} isn't what the splitter writes", file.display());
            return Err(std::io::Error::other(cause));
        };
        let sample = |i: usize| piece.get(i).copied().unwrap_or(0);
        let joint = |k: usize| k * PIECE - FADE / 2;
        let from = if k == 0 { 0 } else { joint(k) - first(k) };
        let to = if k + 1 == pieces.len() {
            frames
        } else {
            joint(k + 1)
        } - first(k);
        for i in 0..(to - from) * 2 {
            let mut now = sample(from * 2 + i);
            if let Some(&before) = before.get(i) {
                let part = (i / 2) as f64 / FADE as f64;
                now = (f64::from(before) * (1.0 - part) + f64::from(now) * part).round() as i16;
            }
            out.write_all(&now.to_le_bytes())?;
        }
        before = (to * 2..(to + FADE) * 2).map(sample).collect();
    }
    out.flush()
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    #[test]
    fn the_pieces_join_into_the_whole_sound() {
        for frames in [
            0,
            1,
            PIECE,
            PIECE + MARGIN,
            PIECE + MARGIN + 1,
            3 * PIECE + 7,
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = |name: &str| dir.path().join(name);
            // Left and right differ, and no two moments near each other match.
            let sound: Vec<i16> = (0..frames)
                .flat_map(|i| [(i % 30_011) as i16, -((i % 29_989) as i16)])
                .collect();
            let bytes: Vec<u8> = sound.iter().flat_map(|s| s.to_le_bytes()).collect();
            std::fs::write(path("audio.pcm"), bytes).unwrap();
            let (pieces, fail) = (Cell::new(0), Cell::new(true));
            // The "voice" is all of it, and the "background" none.
            let one = |input: &Path, [voice, background]: [&Path; 2]| {
                let (samples, ..) = wav::read_all(input).unwrap();
                assert!(samples.len() / 2 <= 253_440, "more than one block");
                if pieces.get() == 1 && fail.replace(false) {
                    return Err(TransformError::new("stopped"));
                }
                pieces.set(pieces.get() + 1);
                std::fs::copy(input, voice).unwrap();
                let none = vec![0; samples.len() * 2];
                let silence = [wav::header(none.len(), 2, RATE), none].concat();
                std::fs::write(background, silence).unwrap();
                Ok(())
            };
            let split = || {
                split(
                    &path("audio.pcm"),
                    &path("split"),
                    [&path("voice.wav"), &path("background.wav")],
                    one,
                    |_| {},
                )
            };
            if frames > PIECE + MARGIN {
                split().unwrap_err();
                assert!(
                    !path("voice.wav").exists(),
                    "it stopped at the second piece"
                );
            }
            split().unwrap();

            let (voice, ..) = wav::read_all(&path("voice.wav")).unwrap();
            assert!(voice == sound, "{frames} frames");
            let (background, ..) = wav::read_all(&path("background.wav")).unwrap();
            assert!(background == vec![0; sound.len()]);
            // Going on after it stopped, the first piece isn't split again.
            let count = frames.saturating_sub(MARGIN).div_ceil(PIECE).max(1);
            assert_eq!(pieces.get(), count);
            assert!(!path("split").exists());
        }
    }
}
