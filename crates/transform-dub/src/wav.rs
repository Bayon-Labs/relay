//! 16-bit PCM WAV files.

use std::path::Path;

/// Its samples, all channels interleaved, how many those are, and its rate.
pub(crate) fn read_all(path: &Path) -> Option<(Vec<i16>, usize, u32)> {
    let bytes = std::fs::read(path).ok()?;
    if bytes.get(..4)? != b"RIFF" || bytes.get(8..12)? != b"WAVE" {
        return None;
    }
    let (mut at, mut format) = (12, None);
    while at + 8 <= bytes.len() {
        let size = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().ok()?) as usize;
        let body = bytes.get(at + 8..(at + 8 + size).min(bytes.len()))?;
        match &bytes[at..at + 4] {
            b"fmt " => {
                let bits = u16::from_le_bytes(body.get(14..16)?.try_into().ok()?);
                if u16::from_le_bytes(body.get(..2)?.try_into().ok()?) != 1 || bits != 16 {
                    return None;
                }
                let channels = u16::from_le_bytes(body.get(2..4)?.try_into().ok()?);
                let rate = u32::from_le_bytes(body.get(4..8)?.try_into().ok()?);
                format = Some((usize::from(channels.max(1)), rate));
            }
            b"data" => {
                let (channels, rate) = format?;
                let samples = body.as_chunks::<2>().0.iter();
                let samples = samples.map(|b| i16::from_le_bytes(*b)).collect();
                return Some((samples, channels, rate));
            }
            _ => {}
        }
        // Chunks are padded to an even length.
        at += 8 + size + size % 2;
    }
    None
}

/// Its samples, the channels mixed into one, and its rate.
pub(crate) fn read(path: &Path) -> Option<(Vec<i16>, u32)> {
    let (samples, channels, rate) = read_all(path)?;
    if channels == 1 {
        return Some((samples, rate));
    }
    let mixed = |all: &[i16]| {
        let sum: i32 = all.iter().map(|&s| i32::from(s)).sum();
        (sum / channels as i32) as i16
    };
    Some((samples.chunks(channels).map(mixed).collect(), rate))
}

/// Writes one channel.
pub(crate) fn write(path: &Path, samples: &[i16], rate: u32) -> std::io::Result<()> {
    let mut wav = header(samples.len() * 2, 1, rate);
    wav.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
    std::fs::write(path, wav)
}

/// What comes before this many `bytes` of samples.
pub(crate) fn header(bytes: usize, channels: u16, rate: u32) -> Vec<u8> {
    let frame = channels * 2;
    let mut header = b"RIFF".to_vec();
    header.extend((36 + bytes as u32).to_le_bytes());
    header.extend(b"WAVEfmt \x10\0\0\0\x01\0");
    header.extend(channels.to_le_bytes());
    header.extend(rate.to_le_bytes());
    header.extend((rate * u32::from(frame)).to_le_bytes());
    header.extend(frame.to_le_bytes());
    header.extend(b"\x10\0data");
    header.extend((bytes as u32).to_le_bytes());
    header
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wavs_are_read_and_written() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.wav");
        write(&path, &[1, -1], 16000).unwrap();
        assert_eq!(read(&path), Some((vec![1, -1], 16000)));

        // ffmpeg puts a chunk of its own first.
        let mut wav = header(8, 2, 44100);
        wav.splice(36..36, *b"LIST\x03\0\0\0abc\0");
        wav.extend(b"\x01\0\x03\0\xff\xff\xfd\xff");
        std::fs::write(&path, wav).unwrap();
        assert_eq!(read_all(&path), Some((vec![1, 3, -1, -3], 2, 44100)));
        assert_eq!(read(&path), Some((vec![2, -2], 44100)));

        std::fs::write(&path, b"not a wav").unwrap();
        assert_eq!(read(&path), None);
    }
}
