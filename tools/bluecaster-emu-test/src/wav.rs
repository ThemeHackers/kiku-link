//! Reads the WAV files that BlueCaster and `bluecaster_decode` write.

use std::path::Path;

/// One list of samples (-1.0 to 1.0) per channel
#[derive(Debug, Clone, PartialEq)]
pub struct Sound {
    pub rate: u32,
    pub channels: Vec<Vec<f64>>,
}

impl Sound {
    /// Samples per channel
    pub fn length(&self) -> usize {
        self.channels.first().map_or(0, Vec::len)
    }
}

pub fn read(path: &Path) -> Result<Sound, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    parse(&bytes).ok_or_else(|| format!("{}: not a PCM WAV file of 16, 24 or 32 bits", path.display()))
}

fn number(bytes: &[u8], at: usize, size: usize) -> Option<u32> {
    let bytes = bytes.get(at..at + size)?;
    Some(bytes.iter().rev().fold(0, |n, &b| n << 8 | u32::from(b)))
}

fn parse(bytes: &[u8]) -> Option<Sound> {
    if bytes.get(..4)? != b"RIFF" || bytes.get(8..12)? != b"WAVE" {
        return None;
    }
    let (mut at, mut format) = (12, None);
    loop {
        let (name, size) = (bytes.get(at..at + 4)?, number(bytes, at + 4, 4)? as usize);
        let body = at + 8;
        match name {
            b"fmt " => {
                let (kind, channels) = (number(bytes, body, 2)?, number(bytes, body + 2, 2)? as usize);
                let (rate, bits) = (number(bytes, body + 4, 4)?, number(bytes, body + 14, 2)?);
                // PCM, also in the extensible form
                if !matches!(kind, 1 | 0xFFFE) || channels == 0 || !matches!(bits, 16 | 24 | 32) {
                    return None;
                }
                format = Some((channels, rate, bits as usize / 8));
            }
            b"data" => {
                let (channels, rate, width) = format?;
                let size = size / (channels * width) * (channels * width);
                let data = bytes.get(body..body + size)?;
                return Some(Sound { rate, channels: samples(data, channels, width) });
            }
            _ => {}
        }
        // A chunk of odd size is followed by one byte to fill up
        at = body + size + (size & 1);
    }
}

fn samples(data: &[u8], channels: usize, width: usize) -> Vec<Vec<f64>> {
    let full = (1u64 << (8 * width - 1)) as f64;
    let mut out = vec![Vec::with_capacity(data.len() / width / channels); channels];
    for (i, sample) in data.chunks_exact(width).enumerate() {
        // Into the top bytes of an i32, then down again: that extends the sign
        let mut top = [0; 4];
        top[4 - width..].copy_from_slice(sample);
        let value = i32::from_le_bytes(top) >> (32 - 8 * width);
        out[i % channels].push(f64::from(value) / full);
    }
    out
}

/// A WAV file of 16-bit samples, for the tests
#[cfg(test)]
pub fn write_16(rate: u32, channels: &[Vec<f64>]) -> Vec<u8> {
    let count = channels.len();
    let length = channels.first().map_or(0, Vec::len);
    let data: Vec<u8> = (0..length)
        .flat_map(|i| channels.iter().map(move |c| (c[i] * 32767.0).round() as i16))
        .flat_map(i16::to_le_bytes)
        .collect();
    let mut out = b"RIFF".to_vec();
    out.extend((36 + data.len() as u32).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend((count as u16).to_le_bytes());
    out.extend(rate.to_le_bytes());
    out.extend((rate * count as u32 * 2).to_le_bytes());
    out.extend((count as u16 * 2).to_le_bytes());
    out.extend(16u16.to_le_bytes());
    out.extend(b"data");
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(data);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_of_every_width_keep_their_sign() {
        assert_eq!(samples(&[0x00, 0x40, 0x00, 0xC0], 2, 2), [[0.5], [-0.5]]);
        assert_eq!(samples(&[0, 0, 0x40, 0, 0, 0xC0], 1, 3), [[0.5, -0.5]]);
        assert_eq!(samples(&[0, 0, 0, 0x40, 0, 0, 0, 0xC0], 1, 4), [[0.5, -0.5]]);
    }

    #[test]
    fn a_file_is_read_with_unknown_chunks_and_not_when_cut_short() {
        let mut file = write_16(48000, &[vec![0.0, 0.5], vec![1.0, -1.0]]);
        let extra: Vec<u8> = b"LIST".iter().copied().chain(3u32.to_le_bytes()).chain([1, 2, 3, 0]).collect();
        file.splice(36..36, extra);
        let sound = parse(&file).expect("a WAV file");
        assert_eq!((sound.rate, sound.channels.len(), sound.length()), (48000, 2, 2));
        assert!((sound.channels[0][1] - 0.5).abs() < 1e-4);
        assert_eq!(parse(&file[..file.len() - 1]), None);
        assert_eq!(parse(b"RIFF"), None);
    }
}
