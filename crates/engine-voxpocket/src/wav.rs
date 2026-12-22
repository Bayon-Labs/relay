//! Reads how long a WAV is from its header.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

pub(crate) fn seconds(path: &Path) -> io::Result<f64> {
    let bad = || io::Error::new(io::ErrorKind::InvalidData, "not a WAV file");
    let mut file = File::open(path)?;
    let mut riff = [0; 12];
    file.read_exact(&mut riff)?;
    if &riff[..4] != b"RIFF" || &riff[8..] != b"WAVE" {
        return Err(bad());
    }
    let mut bytes_per_second = None;
    loop {
        let mut header = [0; 8];
        file.read_exact(&mut header)?;
        let size = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
        match &header[..4] {
            b"fmt " => {
                let mut format = [0; 12];
                file.read_exact(&mut format)?;
                let rate = u32::from_le_bytes([format[8], format[9], format[10], format[11]]);
                bytes_per_second = Some(rate).filter(|rate| *rate > 0);
                file.seek(SeekFrom::Current(i64::from(size) - 12))?;
            }
            b"data" => return Ok(f64::from(size) / f64::from(bytes_per_second.ok_or_else(bad)?)),
            _ => {
                // Chunks are padded to an even length.
                file.seek(SeekFrom::Current(i64::from(size) + i64::from(size % 2)))?;
            }
        }
    }
}
