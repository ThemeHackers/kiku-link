//! The microphone into a WAV file instead of a render endpoint (the
//! developer CLI's `--mic-output <path>.wav`, the emulator tests): mono
//! 16-bit PCM at the voice rate, as it comes off the voice link, with no
//! prefill or drift control. The A2DP sink tool writes interleaved stereo
//! the same way ([`WavSink::create_channels`]).
//!
//! With [`CLOCK_PPM`] set, for the emulator tests, a mono file is what an
//! output device with a clock of its own would play instead: through the
//! prefill and [`crate::VoiceFeed`], paced in real time.

use std::fs::File;
use std::io::{self, BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::render::{Endpoint, Feeder, PcmConsumer, PcmProducer, RenderError, pcm_channel};

/// The log target this module had in voice-link, which log filters match on
const LOG_TARGET: &str = "voice_link::wav";

/// How often the writer thread drains the queue
const DRAIN_EVERY: Duration = Duration::from_millis(20);
/// The header's sizes are brought up to date about this often, so a file
/// of a process that was killed still plays
const HEADER_EVERY: u32 = 50;

/// The environment variable with how much faster than the PC's the clock of
/// the played file is, in ppm (below 0: slower)
const CLOCK_PPM: &str = "BLUECASTER_WAV_CLOCK_PPM";
/// What waits before a played file starts, as before an output device
const PLAYED_PREFILL_MS: u32 = 40;
/// A played file takes this much at a time, as most output devices do
const PLAYED_PERIOD_MS: u32 = 10;

fn clock_ppm() -> Option<i32> {
    let ppm = std::env::var(CLOCK_PPM).ok()?.parse().ok()?;
    (-10_000..=10_000).contains(&ppm).then_some(ppm)
}

/// Writes what its [`PcmProducer`] gets to a mono 16-bit WAV file
pub struct WavSink {
    path: PathBuf,
    rate: u32,
    channels: u16,
    producer: Option<PcmProducer>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<io::Result<u64>>>,
}

impl WavSink {
    /// Creates (truncates) `path` and starts the writer thread "voice-wav"
    pub fn create(path: &Path, rate: u32) -> io::Result<WavSink> {
        Self::create_channels(path, rate, 1)
    }

    /// A WAV file of `channels` interleaved channels: the producer takes
    /// interleaved samples
    pub fn create_channels(path: &Path, rate: u32, channels: u16) -> io::Result<WavSink> {
        let channels = channels.max(1);
        let mut file = BufWriter::new(File::create(path)?);
        file.write_all(&header(rate, channels, 0))?;
        // A second of room: the thread drains every 20 ms
        let (producer, consumer) = pcm_channel(rate as usize * usize::from(channels));
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = stop.clone();
        let clock = clock_ppm().filter(|_| channels == 1);
        let thread = thread::Builder::new().name("voice-wav".into()).spawn(move || match clock {
            Some(ppm) => play_loop(file, rate, ppm, consumer, &thread_stop),
            None => write_loop(file, rate, channels, consumer, &thread_stop),
        })?;
        if let Some(ppm) = clock {
            tracing::info!(target: LOG_TARGET, "voice link: the WAV file plays by a clock {ppm:+} ppm fast");
        }
        tracing::info!(target: LOG_TARGET, "voice link: WAV file {} ({rate} Hz, {channels} ch)", path.display());
        Ok(WavSink { path: path.to_owned(), rate, channels, producer: Some(producer), stop, thread: Some(thread) })
    }

    /// The producer side (once; later calls get None)
    pub fn producer(&mut self) -> Option<PcmProducer> {
        self.producer.take()
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }
}

impl Drop for WavSink {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        match self.thread.take().map(JoinHandle::join) {
            Some(Ok(Ok(samples))) => tracing::info!(target: LOG_TARGET,
                "voice link: {} written, {samples} samples ({:.1} s)",
                self.path.display(),
                samples as f64 / f64::from(self.rate) / f64::from(self.channels)
            ),
            Some(Ok(Err(e))) => {
                tracing::warn!(target: LOG_TARGET, "voice link: writing {} failed: {e}", self.path.display())
            }
            _ => {
                tracing::warn!(target: LOG_TARGET, "voice link: the WAV writer of {} stopped unexpectedly", self.path.display())
            }
        }
    }
}

impl std::fmt::Debug for WavSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WavSink").field("path", &self.path).field("rate", &self.rate).finish()
    }
}

fn write_loop(
    mut file: BufWriter<File>,
    rate: u32,
    channels: u16,
    mut queue: PcmConsumer,
    stop: &AtomicBool,
) -> io::Result<u64> {
    let mut buf = vec![0i16; rate as usize];
    let mut bytes = Vec::with_capacity(buf.len() * 2);
    let mut frames = 0u64;
    let mut rounds = 0u32;
    loop {
        let last = stop.load(Ordering::Acquire);
        // More than one buffer when this thread was held back
        loop {
            let n = queue.pop(&mut buf);
            if n > 0 {
                bytes.clear();
                bytes.extend(buf[..n].iter().flat_map(|s| s.to_le_bytes()));
                file.write_all(&bytes)?;
                frames += n as u64;
            }
            if n < buf.len() {
                break;
            }
        }
        rounds += 1;
        if last || rounds.is_multiple_of(HEADER_EVERY) {
            update_header(&mut file, rate, channels, frames)?;
        }
        if last {
            file.flush()?;
            return Ok(frames);
        }
        thread::sleep(DRAIN_EVERY);
    }
}

/// A file that takes audio as an output device does
struct Played {
    file: BufWriter<File>,
    rate: u32,
    started: Instant,
    /// Samples a second of the PC's clock
    speed: f64,
    written: u64,
    failed: Option<io::Error>,
}

impl Played {
    fn save(&mut self, samples: &[i16]) -> io::Result<()> {
        for s in samples {
            self.file.write_all(&s.to_le_bytes())?;
        }
        let before = self.written / u64::from(self.rate);
        self.written += samples.len() as u64;
        if self.written / u64::from(self.rate) > before {
            update_header(&mut self.file, self.rate, 1, self.written)?;
        }
        Ok(())
    }
}

impl Endpoint for Played {
    fn wait_space(&mut self) -> Result<usize, RenderError> {
        let period = u64::from(self.rate * PLAYED_PERIOD_MS / 1000).max(1);
        if (self.started.elapsed().as_secs_f64() * self.speed) as u64 >= self.written + period {
            return Ok(period as usize);
        }
        thread::sleep(Duration::from_millis(2));
        Ok(0)
    }

    fn write(&mut self, samples: &[i16]) -> Result<(), RenderError> {
        self.failed = self.save(samples).err();
        Ok(())
    }
}

fn play_loop(file: BufWriter<File>, rate: u32, ppm: i32, queue: PcmConsumer, stop: &AtomicBool) -> io::Result<u64> {
    let speed = f64::from(rate) * (1.0 + f64::from(ppm) * 1e-6);
    let mut played = Played { file, rate, started: Instant::now(), speed, written: 0, failed: None };
    let mut feeder = Feeder::new(rate, (rate * PLAYED_PREFILL_MS / 1000) as usize, queue);
    while !stop.load(Ordering::Acquire) {
        feeder.step(&mut played).map_err(io::Error::other)?;
        if let Some(e) = played.failed.take() {
            return Err(e);
        }
    }
    update_header(&mut played.file, rate, 1, played.written)?;
    played.file.flush()?;
    Ok(played.written)
}

/// Rewrites the header for `samples` samples, then goes back to the end
fn update_header(file: &mut BufWriter<File>, rate: u32, channels: u16, samples: u64) -> io::Result<()> {
    file.seek(SeekFrom::Start(0))?;
    file.write_all(&header(rate, channels, samples))?;
    file.seek(SeekFrom::End(0))?;
    Ok(())
}

/// The 44-byte RIFF header of 16-bit PCM with `samples` samples (all
/// channels)
pub(crate) fn header(rate: u32, channels: u16, samples: u64) -> [u8; 44] {
    let data = (samples * 2).min(u64::from(u32::MAX - 36)) as u32;
    let align = 2 * channels;
    let mut h = [0u8; 44];
    h[0..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&(36 + data).to_le_bytes());
    h[8..12].copy_from_slice(b"WAVE");
    h[12..16].copy_from_slice(b"fmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..22].copy_from_slice(&1u16.to_le_bytes()); // PCM
    h[22..24].copy_from_slice(&channels.to_le_bytes());
    h[24..28].copy_from_slice(&rate.to_le_bytes());
    h[28..32].copy_from_slice(&(rate * u32::from(align)).to_le_bytes());
    h[32..34].copy_from_slice(&align.to_le_bytes());
    h[34..36].copy_from_slice(&16u16.to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data.to_le_bytes());
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_a_playable_mono_wav() {
        let path = std::env::temp_dir().join(format!("voice-link-wav-{}.wav", std::process::id()));
        {
            let mut sink = WavSink::create(&path, 16_000).unwrap();
            let mut p = sink.producer().unwrap();
            assert!(sink.producer().is_none());
            let pcm: Vec<i16> = (0..1600).map(|i| i as i16).collect();
            assert_eq!(p.push(&pcm), 1600);
        }
        let data = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(data.len(), 44 + 3200);
        assert_eq!(&data[..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(data[4..8].try_into().unwrap()), 36 + 3200);
        assert_eq!(u32::from_le_bytes(data[24..28].try_into().unwrap()), 16_000);
        assert_eq!(u32::from_le_bytes(data[40..44].try_into().unwrap()), 3200);
        assert_eq!(&data[44..48], &[0, 0, 1, 0]);
    }

    #[test]
    fn the_end_of_a_full_queue_is_written() {
        // A second of stereo is queued when the sink ends (the writer was
        // held back): twice the writer's buffer
        let path = std::env::temp_dir().join(format!("voice-link-wav-full-{}.wav", std::process::id()));
        let pcm: Vec<i16> = (0..16_000).map(|i| i as i16).collect();
        let (mut producer, consumer) = pcm_channel(pcm.len());
        assert_eq!(producer.push(&pcm), pcm.len());
        let mut file = BufWriter::new(File::create(&path).unwrap());
        file.write_all(&header(8_000, 2, 0)).unwrap();
        assert_eq!(write_loop(file, 8_000, 2, consumer, &AtomicBool::new(true)).unwrap(), 16_000);
        let data = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        let audio: Vec<i16> = data[44..].as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect();
        assert_eq!(audio.len(), pcm.len());
        assert!(audio == pcm);
    }

    #[test]
    fn a_played_file_keeps_to_its_own_clock() {
        let path = std::env::temp_dir().join(format!("voice-link-wav-played-{}.wav", std::process::id()));
        let (mut producer, consumer) = pcm_channel(16_000);
        producer.push(&[8192; 12_000]);
        let mut file = BufWriter::new(File::create(&path).unwrap());
        file.write_all(&header(16_000, 1, 0)).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = stop.clone();
        let thread = thread::spawn(move || play_loop(file, 16_000, -5000, consumer, &thread_stop));
        thread::sleep(Duration::from_millis(400));
        stop.store(true, Ordering::Release);
        let written = thread.join().unwrap().unwrap();
        let data = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        // At least most of the time, in whole periods
        assert!(written >= 4800 && written.is_multiple_of(160), "{written}");
        assert_eq!(data.len() as u64, 44 + written * 2);
        assert_eq!(u32::from_le_bytes(data[40..44].try_into().unwrap()) as u64, written * 2);
        assert_eq!(i16::from_le_bytes(data[44 + 400..44 + 402].try_into().unwrap()), 8192);
    }

    #[test]
    fn writes_a_stereo_wav() {
        let path = std::env::temp_dir().join(format!("voice-link-wav-stereo-{}.wav", std::process::id()));
        {
            let mut sink = WavSink::create_channels(&path, 48_000, 2).unwrap();
            let mut p = sink.producer().unwrap();
            assert_eq!(p.push(&[1, -1, 2, -2]), 4);
        }
        let data = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(data.len(), 44 + 8);
        assert_eq!(u16::from_le_bytes(data[22..24].try_into().unwrap()), 2);
        assert_eq!(u32::from_le_bytes(data[28..32].try_into().unwrap()), 48_000 * 4);
        assert_eq!(u16::from_le_bytes(data[32..34].try_into().unwrap()), 4);
        assert_eq!(&data[44..], &[1, 0, 0xFF, 0xFF, 2, 0, 0xFE, 0xFF]);
    }
}
