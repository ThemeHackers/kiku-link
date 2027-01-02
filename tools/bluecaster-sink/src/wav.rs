//! Writes decoded audio to a WAV file. The file is made with the first audio.

use std::fs::File;
use std::io::{self, BufWriter, Seek, SeekFrom, Write};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Format {
    pub rate: u32,
    pub channels: u16,
    /// Bytes for each sample
    pub width: u16,
}

pub struct WavFile {
    path: PathBuf,
    open: Option<(BufWriter<File>, Format, u32)>,
    /// It could not be written: nothing more is tried
    failed: Option<io::Error>,
}

fn header(format: Format, length: u32) -> Vec<u8> {
    const PCM: u16 = 1;
    let Format { rate, channels, width } = format;
    let frame = channels * width;
    [
        &b"RIFF"[..],
        &length.saturating_add(36).to_le_bytes(),
        b"WAVEfmt ",
        &16u32.to_le_bytes(),
        &PCM.to_le_bytes(),
        &channels.to_le_bytes(),
        &rate.to_le_bytes(),
        &(rate * u32::from(frame)).to_le_bytes(),
        &frame.to_le_bytes(),
        &(8 * width).to_le_bytes(),
        b"data",
        &length.to_le_bytes(),
    ]
    .concat()
}

impl WavFile {
    pub fn new(path: PathBuf) -> WavFile {
        WavFile { path, open: None, failed: None }
    }

    /// Audio of another format than the first is left out
    pub fn write(&mut self, pcm: &[u8], format: Format) {
        if pcm.is_empty() || self.failed.is_some() {
            return;
        }
        self.failed = self.try_write(pcm, format).err();
    }

    fn try_write(&mut self, pcm: &[u8], format: Format) -> io::Result<()> {
        let (file, first, length) = match &mut self.open {
            Some(open) => open,
            None => {
                let mut file = BufWriter::new(File::create(&self.path)?);
                file.write_all(&header(format, 0))?;
                self.open.insert((file, format, 0))
            }
        };
        if *first == format {
            file.write_all(pcm)?;
            *length = length.saturating_add(pcm.len() as u32);
        }
        Ok(())
    }

    /// Completes the file. An error is one of any write to it
    pub fn close(mut self) -> io::Result<()> {
        if let Some(e) = self.failed.take() {
            return Err(e);
        }
        let Some((mut file, format, length)) = self.open.take() else { return Ok(()) };
        file.seek(SeekFrom::Start(0))?;
        file.write_all(&header(format, length))?;
        file.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_has_its_length_and_one_format() {
        let path = std::env::temp_dir().join(format!("bluecaster-sink-{}.wav", std::process::id()));
        let format = Format { rate: 48000, channels: 2, width: 2 };
        let mut wav = WavFile::new(path.clone());
        wav.write(&[], format);
        assert!(!path.exists());
        wav.write(&[1, 2, 3, 4], format);
        wav.write(&[9; 6], Format { width: 3, ..format });
        wav.write(&[5, 6, 7, 8], format);
        wav.close().unwrap();
        let bytes = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(
            (&bytes[4..8], &bytes[40..44], &bytes[44..]),
            (&[44, 0, 0, 0][..], &[8, 0, 0, 0][..], &[1, 2, 3, 4, 5, 6, 7, 8][..])
        );
        assert_eq!(bytes[24..36], [0x80, 0xBB, 0, 0, 0, 0xEE, 2, 0, 4, 0, 16, 0]);
    }
}
