//! From a cable's reads to the [`Sink`]: the format each stream has, lost
//! audio, and silence while nothing plays. The driver hands out full-scale
//! samples and says how loud they are meant to be; they get that loud here.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use audio_driver_proto::volume::{self, Ramp, UNITY};
use audio_driver_proto::{FLAG_END, FLAG_PROTECTED, Format as StreamFormat, PacketHeader};
use resample::Resampler;

use super::READ_AUDIO;
use crate::silence::SilenceFill;
use crate::{CaptureOptions, Format, Shared, Sink};

/// Channels of what the sink gets
const CHANNELS: usize = 2;
/// The packet length until the first packet tells it
const USUAL_PERIOD: Duration = Duration::from_millis(10);
/// Frames of a read at most: 16-bit stereo
const MAX_FRAMES: usize = READ_AUDIO / 4;

/// Why a read cannot be used
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Unusable {
    Header,
    /// The driver offers stereo only so far
    Channels(u16),
}

impl std::fmt::Display for Unusable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unusable::Header => f.write_str("a read with a header that makes no sense"),
            Unusable::Channels(n) => write!(f, "a stream with {n} channels"),
        }
    }
}

/// Where the last read left off
#[derive(Clone, Copy)]
struct Place {
    stream: u32,
    format: StreamFormat,
    /// The position the next audio of the stream has, in its frames
    next: u64,
    protected: bool,
    /// The volume of the next frame
    volume: Ramp,
}

pub(super) struct Feed {
    format: Format,
    sink: Box<dyn Sink>,
    shared: Arc<Shared>,
    /// None before the first read
    place: Option<Place>,
    /// From the stream's rate; None while that is the sink's
    resampler: Option<Resampler>,
    /// How long the longest packet so far was
    period: Duration,
    /// The fill stays half a period behind (CaptureOptions::silence_behind)
    behind: bool,
    fill: Option<SilenceFill>,
    /// When the last packet came (None at the start and after a fill)
    last_packet: Option<Duration>,
    samples: Vec<f32>,
    converted: Vec<f32>,
    bytes: Vec<u8>,
}

impl Feed {
    /// The source starts at time zero of the `now` the functions below take.
    /// `format`: 32-bit float stereo.
    pub fn new(format: Format, options: &CaptureOptions, sink: Box<dyn Sink>, shared: Arc<Shared>) -> Feed {
        debug_assert_eq!(format.bytes_per_frame(), CHANNELS * size_of::<f32>());
        let mut feed = Feed {
            format,
            sink,
            shared,
            place: None,
            resampler: None,
            period: USUAL_PERIOD,
            behind: options.silence_behind,
            fill: None,
            last_packet: None,
            samples: Vec::with_capacity(MAX_FRAMES * CHANNELS),
            converted: Vec::new(),
            bytes: Vec::with_capacity(MAX_FRAMES * format.bytes_per_frame()),
        };
        if options.fill_silence {
            feed.fill = Some(feed.new_fill(Duration::ZERO));
        }
        feed
    }

    fn new_fill(&self, now: Duration) -> SilenceFill {
        let behind = if self.behind { self.period / 2 } else { Duration::ZERO };
        SilenceFill::new(self.format.sample_rate, self.period, now).stay_behind(behind)
    }

    /// A completed read
    pub fn read(&mut self, read: &[u8], now: Duration) -> Result<(), Unusable> {
        let (header, audio) = PacketHeader::split(read).ok_or(Unusable::Header)?;
        let f = header.format;
        if usize::from(f.channels) != CHANNELS {
            return Err(Unusable::Channels(f.channels));
        }
        let lost = self.follow(&header, (audio.len() / f.block()) as u64);
        if lost > 0 {
            // In the sink's frames
            let lost = (lost * u64::from(self.format.sample_rate)).div_ceil(u64::from(f.sample_rate));
            self.shared.discontinuities.fetch_add(1, Ordering::Relaxed);
            self.shared.lost_frames.fetch_add(lost, Ordering::Relaxed);
            self.sink.discontinuity(Some(lost));
        }
        if !audio.is_empty() {
            self.pace(audio.len() / f.block(), f.sample_rate, now);
            self.deliver(audio, f.container_bits, header.levels.map(volume::gain));
        }
        Ok(())
    }

    /// Takes over the read's place in its stream: the stream's frames missing
    /// before it. Unlike a loopback's, the position is exact, so nothing has
    /// to be guessed, also right after the start.
    fn follow(&mut self, header: &PacketHeader, frames: u64) -> u64 {
        let before = self.place;
        let protected = header.flags & FLAG_PROTECTED != 0;
        let f = header.format;
        let same = before.filter(|p| p.stream == header.stream && p.format == header.format);
        // A stream begins at the volume that is set, without a ramp
        let volume = same.map_or_else(|| Ramp::new(f.sample_rate, header.levels), |p| p.volume);
        if same.is_none() {
            tracing::debug!("cable: a stream of {} Hz, {} of {} bit", f.sample_rate, f.valid_bits, f.container_bits);
            let rate = self.format.sample_rate;
            self.resampler = (f.sample_rate != rate).then(|| Resampler::new(f.sample_rate, rate, CHANNELS, MAX_FRAMES));
        }
        if protected && before.is_none_or(|p| !p.protected) {
            tracing::info!("cable: copy-protected audio, silence in its place");
        }
        // A stream that ended starts at 0 again, with the same number. The
        // read that says so holds no audio and may be missing.
        let ended = header.flags & FLAG_END != 0;
        let next = if ended { 0 } else { header.position.saturating_add(frames) };
        self.place = Some(Place { stream: header.stream, format: header.format, next, protected, volume });
        match before {
            _ if ended => 0,
            // It played before the source was there
            None => 0,
            Some(p) if p.stream == header.stream && header.position >= p.next => header.position - p.next,
            Some(_) => header.position,
        }
    }

    /// Notes when a packet came and how long it is
    fn pace(&mut self, frames: usize, rate: u32, now: Duration) {
        if let Some(last) = self.last_packet.replace(now) {
            let gap = now.saturating_sub(last).as_micros() as u64;
            self.shared.packet_gap_us.fetch_max(gap, Ordering::Relaxed);
        }
        let length = Duration::from_micros(frames as u64 * 1_000_000 / u64::from(rate));
        self.shared.period_us.store(length.as_micros() as u64, Ordering::Relaxed);
        if length > self.period {
            // Silence is later due with longer packets
            self.period = length;
            if self.fill.is_some() {
                self.fill = Some(self.new_fill(now));
            }
        }
        if let Some(fill) = &mut self.fill {
            fill.on_audio(now);
        }
    }

    fn deliver(&mut self, audio: &[u8], container_bits: u16, gains: [u32; CHANNELS]) {
        self.samples.clear();
        // Valid bits are at the top: every container reads as full scale
        const SCALE: f32 = 1.0 / (1u32 << 31) as f32;
        let float = |top: [u8; 4]| i32::from_le_bytes(top) as f32 * SCALE;
        match container_bits {
            16 => self.samples.extend(audio.as_chunks::<2>().0.iter().map(|&[a, b]| float([0, 0, a, b]))),
            24 => self.samples.extend(audio.as_chunks::<3>().0.iter().map(|&[a, b, c]| float([0, a, b, c]))),
            _ => self.samples.extend(audio.as_chunks::<4>().0.iter().map(|&s| float(s))),
        }
        // At full volume the samples stay as they are
        if let Some(volume) = self.place.as_mut().map(|p| &mut p.volume).filter(|v| !v.passes(gains)) {
            for frame in self.samples.as_chunks_mut::<CHANNELS>().0 {
                let gains = volume.next(gains);
                *frame = std::array::from_fn(|i| frame[i] * (gains[i] as f32 / UNITY as f32));
            }
        }
        let samples = match &mut self.resampler {
            Some(r) => {
                self.converted.clear();
                r.process(&self.samples, &mut self.converted);
                &self.converted
            }
            None => &self.samples,
        };
        let frames = samples.len() / CHANNELS;
        if frames == 0 {
            return;
        }
        // Windows keeps a stream open for a while after the last app went
        // quiet: with the fill, "audio arrives" stays "something plays"
        if self.fill.is_some() && samples.iter().all(|&s| s == 0.0) {
            self.sink.silence(frames, self.format);
            self.shared.silence_frames.fetch_add(frames as u64, Ordering::Relaxed);
            return;
        }
        self.bytes.clear();
        self.bytes.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
        self.sink.audio(&self.bytes, frames, self.format);
        self.shared.frames.fetch_add(frames as u64, Ordering::Relaxed);
    }

    /// Fills the silence that is due while nothing plays; whether some was
    pub fn fill(&mut self, now: Duration) -> bool {
        let frames = self.fill.as_mut().map_or(0, |fill| fill.poll(now));
        if frames == 0 {
            return false;
        }
        self.sink.silence(frames, self.format);
        self.shared.silence_frames.fetch_add(frames as u64, Ordering::Relaxed);
        self.shared.filled_frames.fetch_add(frames as u64, Ordering::Relaxed);
        // A quiet cable is no late one
        self.last_packet = None;
        if let Some(r) = &mut self.resampler {
            r.reset();
        }
        true
    }
}
