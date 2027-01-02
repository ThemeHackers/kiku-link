//! The microphone render: mono 16-bit PCM from the voice link to an output
//! device (a virtual cable, whose capture side applications use as
//! a microphone).
//!
//! The PCM arrives through a lock-free queue ([`PcmProducer`], pushed on the
//! BTstack or decode thread). On Windows the render thread ("voice-render",
//! MMCSS "Audio") owns every COM object of the stream, as audio-capture's
//! loopback does: WASAPI shared mode, event driven, the stream format i16 at the
//! voice rate in the device's own channel layout with Windows converting
//! the rate (AUTOCONVERTPCM); the mono sample goes to the front left and
//! right (`upmix`). On macOS that thread owns the Core Audio stream, whose
//! real-time callback reads the queue; on Linux it owns the PipeWire stream,
//! which works the same way. What reads the queue ([`VoiceFeed`], the same on
//! every system) writes silence until the queue holds the prefill, silence on
//! an underrun (and primes again), and otherwise plays a little faster or
//! slower to keep the queue near the prefill. The microphone's processing
//! ([`Processing`]) runs there too, on what is read.
//!
//! What opens and feeds the device is the `output` module of each system
//! (`src/windows/`, `src/macos/`, `src/linux/`, `src/portable/`): two thread functions with
//! the same signature. The queues, their feeding and the counters are here.

#[cfg_attr(windows, path = "windows/output.rs")]
#[cfg_attr(target_os = "macos", path = "macos/output.rs")]
#[cfg_attr(target_os = "linux", path = "linux/output.rs")]
#[cfg_attr(not(any(windows, target_os = "macos", target_os = "linux")), path = "portable/output.rs")]
mod output;

#[path = "voice_feed.rs"]
mod voice_feed;

#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
#[path = "cable.rs"]
mod cable;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::drift::{pop_into, push_from};

pub use voice_feed::VoiceFeed;

/// The log target this module had in voice-link, which log filters match on
const LOG_TARGET: &str = "voice_link::render";

/// How long `open` waits for the thread to initialise the client
const OPEN_TIMEOUT: Duration = Duration::from_secs(5);
#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    #[error("no audio output device")]
    NoDevice,
    #[error("audio output device not found: {0}")]
    DeviceNotFound(String),
    #[error("{context} failed: HRESULT 0x{hresult:08x} ({message})")]
    Windows { context: &'static str, hresult: u32, message: String },
    #[error("{context} failed: {message}")]
    Wasapi { context: &'static str, message: String },
    #[error("{context} failed: {message}")]
    CoreAudio { context: &'static str, message: String },
    /// Windows: KikuLink's own cable
    #[error("{0}")]
    Cable(String),
    /// Linux: PipeWire is not running, or not installed
    #[error("cannot connect to PipeWire")]
    NoAudioServer,
    #[error("{context} failed: {message}")]
    PipeWire { context: &'static str, message: String },
    #[error("opening the audio output timed out")]
    Timeout,
    #[error("cannot start the render thread: {0}")]
    Thread(String),
    #[error("the render thread stopped unexpectedly")]
    ThreadGone,
    /// This system can do it, but KikuLink has no code for it there yet
    #[error("{0}: not supported on this system yet")]
    Unsupported(&'static str),
}

impl RenderError {
    /// The Windows error code behind this error, if there is one
    pub fn hresult(&self) -> Option<u32> {
        match self {
            RenderError::Windows { hresult, .. } => Some(*hresult),
            _ => None,
        }
    }
}

/// Counters of a render (frames are mono samples at the voice rate)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RenderStats {
    /// Frames from the queue written to the device
    pub frames_written: u64,
    /// Silence frames written (priming and underruns)
    pub silence_frames: u64,
    /// Times the queue ran dry after it had been primed
    pub underruns: u64,
    /// Frames pushed while the queue was full (lost)
    pub overflow: u64,
    /// Frames left out because they came too late to play: more than the
    /// prefill came before the first sound, or the device paused. Not for the
    /// clocks' sake, which changes the speed instead ([`ratio_ppm`]).
    ///
    /// [`ratio_ppm`]: RenderStats::ratio_ppm
    pub dropped: u64,
    /// No render repeats frames any more: 0, kept for what reads the counters
    pub duplicated: u64,
    /// Frames waiting in the queue now
    pub queued: u64,
    /// The clock correction in effect (ppm; positive: the input is read
    /// faster than real time)
    pub ratio_ppm: i32,
}

#[derive(Debug, Default)]
struct Shared {
    stop: AtomicBool,
    ended: AtomicBool,
    end_error: OnceLock<String>,
    frames_written: AtomicU64,
    silence_frames: AtomicU64,
    underruns: AtomicU64,
    overflow: AtomicU64,
    dropped: AtomicU64,
    queued: AtomicU64,
    ratio_ppm: std::sync::atomic::AtomicI32,
    handoff: Handoff,
}

impl Shared {
    fn stats(&self) -> RenderStats {
        RenderStats {
            frames_written: self.frames_written.load(Ordering::Relaxed),
            silence_frames: self.silence_frames.load(Ordering::Relaxed),
            underruns: self.underruns.load(Ordering::Relaxed),
            overflow: self.overflow.load(Ordering::Relaxed),
            dropped: self.dropped.load(Ordering::Relaxed),
            duplicated: 0,
            queued: self.queued.load(Ordering::Relaxed),
            ratio_ppm: self.ratio_ppm.load(Ordering::Relaxed),
        }
    }
}

/// Pushes mono i16 PCM into a render queue. Lock-free: callable from the
/// BTstack or a decode thread.
pub struct PcmProducer {
    /// None: a second producer of a [`Renderer`], which only counts
    queue: Option<rtrb::Producer<i16>>,
    shared: Arc<Shared>,
    /// The microphone test's tap and the rate of what is pushed
    tap: Option<(crate::MicTap, u32)>,
    /// The processing runs where the queue is read ([`set_processing`]),
    /// the tap there too, after it
    ///
    /// [`set_processing`]: PcmProducer::set_processing
    downstream: bool,
    /// Gets everything pushed as it is pushed ([`PcmProducer::set_copy`])
    copy: Option<PcmCopy>,
}

/// What [`PcmProducer::set_copy`] takes
pub type PcmCopy = Box<dyn FnMut(&[i16]) + Send>;

/// What [`PcmProducer::set_processing`] takes: changes a block in place,
/// where the queue is read (which must not wait: it neither blocks nor
/// allocates)
pub type Processing = Box<dyn FnMut(&mut [i16]) + Send>;

impl PcmProducer {
    /// Everything pushed from now on is also handed to `copy`, raw, on the
    /// pushing thread (which must not wait: `copy` neither blocks nor
    /// allocates)
    pub fn set_copy(&mut self, copy: PcmCopy) {
        self.copy = Some(copy);
    }

    /// Everything pushed from now on also goes to `tap` (as `rate` Hz;
    /// processed, once [`PcmProducer::set_processing`] was called)
    pub fn set_tap(&mut self, tap: crate::MicTap, rate: u32) {
        self.tap = Some((tap.clone(), rate));
        if self.downstream {
            self.shared.handoff.give(None, Some((tap, rate)));
        }
    }

    /// What is pushed goes through `processing` and then to the tap. Both
    /// run where the queue is read (the render
    /// thread, the WAV writer), not on the pushing thread; a queue nobody
    /// reads gets neither.
    pub fn set_processing(&mut self, processing: Processing) {
        self.downstream = true;
        self.shared.handoff.give(Some(processing), self.tap.clone());
    }

    /// Queues as much of `mono_i16` as fits; returns the frames accepted
    /// (the rest is counted as overflow)
    pub fn push(&mut self, mono_i16: &[i16]) -> usize {
        if !self.downstream
            && let Some((tap, rate)) = &self.tap
        {
            tap.feed(*rate, mono_i16);
        }
        if let Some(copy) = self.copy.as_mut() {
            copy(mono_i16);
        }
        let n = self.queue.as_mut().map_or(0, |q| push_from(q, mono_i16));
        if n < mono_i16.len() {
            self.shared.overflow.fetch_add((mono_i16.len() - n) as u64, Ordering::Relaxed);
        }
        n
    }
}

/// The processing and tap a producer hands to the reader of its queue
#[derive(Default)]
struct Handoff {
    given: AtomicBool,
    processor: Mutex<Option<Processing>>,
    tap: Mutex<Option<(crate::MicTap, u32)>>,
}

impl Handoff {
    fn give(&self, processor: Option<Processing>, tap: Option<(crate::MicTap, u32)>) {
        if let Some(p) = processor {
            *self.processor.lock().unwrap_or_else(|e| e.into_inner()) = Some(p);
        }
        if let Some(t) = tap {
            *self.tap.lock().unwrap_or_else(|e| e.into_inner()) = Some(t);
        }
        self.given.store(true, Ordering::Release);
    }

    /// What was given since the last call, without waiting (a lock held
    /// right now: the next call)
    fn take(&self, processor: &mut Option<Processing>, tap: &mut Option<(crate::MicTap, u32)>) {
        if !self.given.swap(false, Ordering::AcqRel) {
            return;
        }
        match (self.processor.try_lock(), self.tap.try_lock()) {
            (Ok(mut p), Ok(mut t)) => {
                if let Some(p) = p.take() {
                    *processor = Some(p);
                }
                if let Some(t) = t.take() {
                    *tap = Some(t);
                }
            }
            _ => self.given.store(true, Ordering::Release),
        }
    }
}

impl std::fmt::Debug for Handoff {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Handoff").field("given", &self.given).finish()
    }
}

impl std::fmt::Debug for PcmProducer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PcmProducer").field("attached", &self.queue.is_some()).finish()
    }
}

/// The other end of a [`pcm_channel`] (what the render thread reads)
pub struct PcmConsumer {
    queue: rtrb::Consumer<i16>,
    shared: Arc<Shared>,
    /// The producer's processing and tap, run on what is read
    processor: Option<Processing>,
    tap: Option<(crate::MicTap, u32)>,
}

impl PcmConsumer {
    /// Moves up to `out.len()` queued frames to `out` (processed); returns
    /// how many
    pub fn pop(&mut self, out: &mut [i16]) -> usize {
        let n = pop_into(&mut self.queue, out);
        self.finish(&mut out[..n]);
        n
    }

    /// Drops up to `n` queued frames, neither processed nor tapped; returns
    /// how many
    fn discard(&mut self, n: usize) -> usize {
        let n = n.min(self.queue.slots());
        if let Ok(chunk) = self.queue.read_chunk(n) {
            chunk.commit_all();
        }
        n
    }

    /// The producer's processing, then its tap, on frames read from the queue
    fn finish(&mut self, pcm: &mut [i16]) {
        self.shared.handoff.take(&mut self.processor, &mut self.tap);
        if let Some(p) = self.processor.as_mut() {
            p(pcm);
        }
        if let Some((tap, rate)) = &self.tap {
            tap.feed(*rate, pcm);
        }
    }

    pub fn queued(&self) -> usize {
        self.queue.slots()
    }

    /// The most frames the queue holds
    fn capacity(&self) -> usize {
        self.queue.buffer().capacity()
    }

    /// The counters both ends share, for a third
    pub fn counters(&self) -> RenderCounters {
        RenderCounters(self.shared.clone())
    }

    /// The counters both ends share
    pub fn stats(&self) -> RenderStats {
        let mut s = self.shared.stats();
        s.queued = self.queue.slots() as u64;
        s
    }
}

impl std::fmt::Debug for PcmConsumer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PcmConsumer").field("queued", &self.queued()).finish()
    }
}

/// The counters of a queue, for whoever has neither of its ends
#[derive(Clone, Debug)]
pub struct RenderCounters(Arc<Shared>);

impl RenderCounters {
    pub fn stats(&self) -> RenderStats {
        self.0.stats()
    }
}

/// A PCM queue of `capacity` frames without a device: what [`Renderer`]
/// uses inside, and for tests and tools that want the decoded audio
pub fn pcm_channel(capacity: usize) -> (PcmProducer, PcmConsumer) {
    let (p, c) = rtrb::RingBuffer::new(capacity.max(1));
    let shared = Arc::new(Shared::default());
    (
        PcmProducer { queue: Some(p), shared: shared.clone(), tap: None, downstream: false, copy: None },
        PcmConsumer { queue: c, shared, processor: None, tap: None },
    )
}

/// The device side of the render loop, so the loop can be tested without
/// WASAPI, and play to a file ([`crate::WavSink`])
pub(crate) trait Endpoint {
    /// Waits for the device (at most about 100 ms) and returns how many
    /// frames it takes now (0 after a timeout)
    fn wait_space(&mut self) -> Result<usize, RenderError>;
    /// Writes `frames` to the device (at most what `wait_space` said)
    fn write(&mut self, frames: &[i16]) -> Result<(), RenderError>;
}

/// The debug line about the last [`SUMMARY_INTERVAL`](crate::SUMMARY_INTERVAL)
/// of the microphone's render
#[derive(Default)]
struct Summary {
    /// The counters at the last line
    window: RenderStats,
}

impl Summary {
    /// Once per interval
    fn log(&mut self, shared: &Shared) {
        let now = shared.stats();
        let w = &self.window;
        tracing::debug!(target: LOG_TARGET,
            "voice link: render last {} s: {} frames, {} silence, {} underruns, {} overflow, \
             {} left out (late), speed {:+} ppm, queue {} frames",
            crate::SUMMARY_INTERVAL.as_secs(),
            now.frames_written - w.frames_written,
            now.silence_frames - w.silence_frames,
            now.underruns - w.underruns,
            now.overflow - w.overflow,
            now.dropped - w.dropped,
            now.ratio_ppm,
            now.queued
        );
        self.window = now;
    }

    /// Once the render has ended
    fn log_totals(shared: &Shared) {
        let s = shared.stats();
        tracing::debug!(target: LOG_TARGET,
            "voice link: render totals: {} frames, {} silence, {} underruns, {} overflow, {} left out (late), \
             speed {:+} ppm",
            s.frames_written,
            s.silence_frames,
            s.underruns,
            s.overflow,
            s.dropped,
            s.ratio_ppm
        );
    }
}

/// Feeds an [`Endpoint`] at the voice rate from the queue ([`VoiceFeed`])
pub(crate) struct Feeder {
    rate: u32,
    feed: VoiceFeed,
    counters: RenderCounters,
    pcm: Vec<i16>,
    /// Frames written since the last summary
    since_summary: u64,
    summary: Summary,
}

impl Feeder {
    /// `prefill` in frames at `rate`, which is the queue's too
    pub fn new(rate: u32, prefill: usize, queue: PcmConsumer) -> Feeder {
        // More than a device asks for at once
        let most = rate as usize / 10;
        Feeder {
            rate,
            counters: queue.counters(),
            feed: VoiceFeed::for_device(queue, rate, prefill, rate),
            pcm: vec![0; most],
            since_summary: 0,
            summary: Summary::default(),
        }
    }

    /// One round: wait for the device, fill what it takes
    pub fn step(&mut self, endpoint: &mut impl Endpoint) -> Result<(), RenderError> {
        let space = endpoint.wait_space()?;
        if space == 0 {
            return Ok(());
        }
        if self.pcm.len() < space {
            self.pcm.resize(space, 0);
        }
        self.feed.fill_pcm(&mut self.pcm[..space]);
        endpoint.write(&self.pcm[..space])?;
        self.since_summary += space as u64;
        if self.since_summary >= u64::from(self.rate) * crate::SUMMARY_INTERVAL.as_secs() {
            self.since_summary = 0;
            self.summary.log(&self.counters.0);
        }
        Ok(())
    }
}

/// PCM going to an output device (the headset microphone)
pub struct Renderer {
    rate: u32,
    shared: Arc<Shared>,
    producer: Mutex<Option<PcmProducer>>,
    thread: Option<JoinHandle<()>>,
}

impl Renderer {
    /// Opens the output device `device_id` (empty: the default one) for mono
    /// i16 at `rate` Hz. On Windows: WASAPI shared mode, event driven, with
    /// Windows converting; the thread "voice-render" runs at MMCSS "Audio".
    /// On macOS: a Core Audio stream. On Linux: a PipeWire stream, or with
    /// the ID `OWN_MICROPHONE` an input device that applications record.
    /// Silence until `prefill_ms` is queued;
    /// silence on underrun; at most 0.5 % faster or slower to follow the
    /// device's clock ([`VoiceFeed`]).
    pub fn open(device_id: &str, rate: u32, prefill_ms: u32) -> Result<Renderer, RenderError> {
        let id = device_id.to_owned();
        Renderer::start(rate, prefill_ms, move |prefill, consumer, ready, shared| {
            output::voice_thread(&id, rate, prefill, consumer, ready, shared);
        })
    }

    /// If the output device `device_id` is the speaker of one of KikuLink's
    /// own cables: puts the PCM on that cable's microphone directly. The cable
    /// then follows the PCM's clock, and no sample is dropped or repeated.
    /// None: it is another device, or this system has no such cables. An
    /// error: the cable cannot be taken (only administrators and services
    /// can, one program at a time), and [`Renderer::open`] still works.
    pub fn open_cable(device_id: &str, rate: u32, prefill_ms: u32) -> Option<Result<Renderer, RenderError>> {
        #[cfg(windows)]
        {
            let microphone = audio_capture::CableMicrophone::of_output(device_id)?;
            Some(microphone.map_err(|e| RenderError::Cable(e.to_string())).and_then(|microphone| {
                Renderer::start(rate, prefill_ms, move |prefill, consumer, ready, shared| {
                    cable::thread(microphone, rate, prefill, consumer, &ready, &shared);
                })
            }))
        }
        #[cfg(not(windows))]
        {
            let _ = (device_id, rate, prefill_ms);
            None
        }
    }

    /// `run` is the render thread: it gets the prefill in frames, the queue,
    /// where to say that the device is open, and the counters.
    fn start(
        rate: u32,
        prefill_ms: u32,
        run: impl FnOnce(usize, PcmConsumer, mpsc::SyncSender<Result<(), RenderError>>, Arc<Shared>) + Send + 'static,
    ) -> Result<Renderer, RenderError> {
        assert!(rate > 0);
        let prefill = (rate as usize * prefill_ms as usize / 1000).max(1);
        // Room for the prefill and generous jitter on top
        let capacity = (prefill * 4).max(rate as usize / 4);
        let (producer, consumer) = pcm_channel(capacity);
        let shared = consumer.shared.clone();
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let thread_shared = shared.clone();
        let thread = thread::Builder::new()
            .name("voice-render".into())
            .spawn(move || run(prefill, consumer, ready_tx, thread_shared))
            .map_err(|e| RenderError::Thread(e.to_string()))?;
        match ready_rx.recv_timeout(OPEN_TIMEOUT) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                let _ = thread.join();
                return Err(e);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                // Stuck inside the system: the thread sees `stop` if the call
                // ever returns
                shared.stop.store(true, Ordering::Release);
                tracing::warn!(target: LOG_TARGET, "voice link: opening the microphone output timed out");
                return Err(RenderError::Timeout);
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let _ = thread.join();
                return Err(RenderError::ThreadGone);
            }
        }
        Ok(Renderer { rate, shared, producer: Mutex::new(Some(producer)), thread: Some(thread) })
    }

    /// The producer side: lock-free, callable from the BTstack or decode
    /// thread. There is one queue: the first call returns its producer; a
    /// later call returns one that only counts what it gets as overflow.
    pub fn producer(&self) -> PcmProducer {
        let taken = self.producer.lock().unwrap_or_else(|e| e.into_inner()).take();
        taken.unwrap_or_else(|| {
            tracing::warn!(target: LOG_TARGET, "voice link: render producer requested twice; the second one is not connected");
            PcmProducer { queue: None, shared: self.shared.clone(), tap: None, downstream: false, copy: None }
        })
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    pub fn stats(&self) -> RenderStats {
        self.shared.stats()
    }

    /// The device went away or failed (removed, disabled, format changed);
    /// nothing more is rendered
    pub fn ended(&self) -> bool {
        self.shared.ended.load(Ordering::Acquire)
    }

    /// Why it ended, once [`Renderer::ended`]
    pub fn end_error(&self) -> Option<&str> {
        self.shared.end_error.get().map(String::as_str)
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl std::fmt::Debug for Renderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Renderer").field("rate", &self.rate).field("stats", &self.stats()).finish()
    }
}

/// The render stream's channel count and the channels that carry the mono
/// microphone (the others stay silent)
#[cfg(any(windows, test))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Layout {
    pub channels: usize,
    pub targets: Vec<usize>,
}

#[cfg(any(windows, test))]
impl Layout {
    /// For a stream of `channels`: the front left and right. Channels follow
    /// the speaker mask's bits from the lowest, and those two are bits 0
    /// and 1, so they are the first two channels; a cable with unnamed
    /// channels (mask 0) puts left and right there by convention too. Not
    /// every channel: an app recording the cable in stereo gets the
    /// device's channels downmixed, and copies in the centre, rear and LFE
    /// would add up there. A mono device gets its only channel.
    pub fn for_device(channels: usize) -> Layout {
        let channels = channels.max(1);
        Layout { channels, targets: (0..channels.min(2)).collect() }
    }

    /// Mono with the centre position, the layout Windows expects for one
    /// channel (used when the device's own layout is refused)
    fn mono() -> Layout {
        Layout { channels: 1, targets: vec![0] }
    }
}

/// Little-endian i16 frames of `layout` from the mono samples
#[cfg(any(windows, test))]
pub(crate) fn upmix(mono: &[i16], layout: &Layout, out: &mut Vec<u8>) {
    out.clear();
    out.reserve(mono.len() * layout.channels * 2);
    for &s in mono {
        let start = out.len();
        out.resize(start + layout.channels * 2, 0);
        for &c in &layout.targets {
            out[start + c * 2..start + c * 2 + 2].copy_from_slice(&s.to_le_bytes());
        }
    }
}

// ---------------------------------------------------------------------------
// Stereo: the A2DP sink tool's music, the same render with stereo frames
// ---------------------------------------------------------------------------

/// A stereo frame: left, right
pub type StereoFrame = [i16; 2];

/// Little-endian i16 frames of `layout` from stereo frames: left and right
/// on the first two channels (the front pair), the others silent; a mono
/// device gets their mean
#[cfg(any(windows, test))]
pub(crate) fn place_stereo(frames: &[StereoFrame], layout: &Layout, out: &mut Vec<u8>) {
    out.clear();
    out.resize(frames.len() * layout.channels * 2, 0);
    for (i, &[l, r]) in frames.iter().enumerate() {
        let at = i * layout.channels * 2;
        if layout.channels == 1 {
            let m = ((i32::from(l) + i32::from(r)) / 2) as i16;
            out[at..at + 2].copy_from_slice(&m.to_le_bytes());
        } else {
            out[at..at + 2].copy_from_slice(&l.to_le_bytes());
            out[at + 2..at + 4].copy_from_slice(&r.to_le_bytes());
        }
    }
}

/// Pushes interleaved stereo i16 into a [`StereoRenderer`]. Lock-free.
pub struct StereoProducer {
    queue: rtrb::Producer<StereoFrame>,
    shared: Arc<Shared>,
}

impl StereoProducer {
    /// Queues as much of `interleaved` (left, right, ...) as fits; returns
    /// the frames accepted (the rest is counted as overflow)
    pub fn push(&mut self, interleaved: &[i16]) -> usize {
        let frames: &[StereoFrame] = interleaved.as_chunks().0;
        let n = push_from(&mut self.queue, frames);
        if n < frames.len() {
            self.shared.overflow.fetch_add((frames.len() - n) as u64, Ordering::Relaxed);
        }
        n
    }

    /// Frames waiting in the queue
    pub fn queued(&self) -> usize {
        self.queue.buffer().capacity() - self.queue.slots()
    }
}

impl std::fmt::Debug for StereoProducer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StereoProducer").finish()
    }
}

/// Stereo PCM to an output device: as [`Renderer`] (the same kind of stream,
/// prefill, silence on an underrun, drift control against the device's
/// clock), with stereo frames on the device's front pair. The thread is
/// "sink-render".
pub struct StereoRenderer {
    rate: u32,
    shared: Arc<Shared>,
    producer: Mutex<Option<StereoProducer>>,
    thread: Option<JoinHandle<()>>,
}

impl StereoRenderer {
    /// Opens `device_id` (empty: the default output) for stereo i16 at
    /// `rate` Hz with `prefill_ms` queued before it plays
    pub fn open(device_id: &str, rate: u32, prefill_ms: u32) -> Result<StereoRenderer, RenderError> {
        assert!(rate > 0);
        let prefill = (rate as usize * prefill_ms as usize / 1000).max(1);
        let capacity = (prefill * 4).max(rate as usize / 2);
        let (producer, consumer) = rtrb::RingBuffer::<StereoFrame>::new(capacity);
        let shared = Arc::new(Shared::default());
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let id = device_id.to_owned();
        let thread_shared = shared.clone();
        let thread = thread::Builder::new()
            .name("sink-render".into())
            .spawn(move || output::stereo_thread(&id, rate, prefill, consumer, ready_tx, thread_shared))
            .map_err(|e| RenderError::Thread(e.to_string()))?;
        match ready_rx.recv_timeout(OPEN_TIMEOUT) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                let _ = thread.join();
                return Err(e);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                shared.stop.store(true, Ordering::Release);
                tracing::warn!(target: LOG_TARGET, "sink render: opening the audio output timed out");
                return Err(RenderError::Timeout);
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let _ = thread.join();
                return Err(RenderError::ThreadGone);
            }
        }
        let producer = StereoProducer { queue: producer, shared: shared.clone() };
        Ok(StereoRenderer { rate, shared, producer: Mutex::new(Some(producer)), thread: Some(thread) })
    }

    /// As [`open`](Self::open), but to a stereo WAV file written as a
    /// device would play it: paced by the system clock, through the same
    /// playout (prefill, clock correction). For tests of the playout with a
    /// source whose clock is off (the emulator).
    pub fn open_paced_wav(path: &std::path::Path, rate: u32, prefill_ms: u32) -> std::io::Result<StereoRenderer> {
        assert!(rate > 0);
        let prefill = (rate as usize * prefill_ms as usize / 1000).max(1);
        let capacity = (prefill * 4).max(rate as usize / 2);
        let (producer, consumer) = rtrb::RingBuffer::<StereoFrame>::new(capacity);
        let shared = Arc::new(Shared::default());
        let mut file = std::io::BufWriter::new(std::fs::File::create(path)?);
        std::io::Write::write_all(&mut file, &crate::wav::header(rate, 2, 0))?;
        let thread_shared = shared.clone();
        let thread = thread::Builder::new()
            .name("sink-render-wav".into())
            .spawn(move || paced_wav_thread(file, rate, prefill, consumer, thread_shared))?;
        tracing::info!(target: LOG_TARGET, "sink render: paced WAV file {} ({rate} Hz stereo)", path.display());
        let producer = StereoProducer { queue: producer, shared: shared.clone() };
        Ok(StereoRenderer { rate, shared, producer: Mutex::new(Some(producer)), thread: Some(thread) })
    }

    /// The producer (once; later calls get None)
    pub fn producer(&self) -> Option<StereoProducer> {
        self.producer.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// Counters in frames (stereo frames at the rate)
    pub fn stats(&self) -> RenderStats {
        self.shared.stats()
    }

    pub fn ended(&self) -> bool {
        self.shared.ended.load(Ordering::Acquire)
    }

    pub fn end_error(&self) -> Option<&str> {
        self.shared.end_error.get().map(String::as_str)
    }
}

impl Drop for StereoRenderer {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl std::fmt::Debug for StereoRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StereoRenderer").field("rate", &self.rate).field("stats", &self.stats()).finish()
    }
}

/// Most the stereo playout corrects a clock offset by (a phone's crystal is
/// some tens of ppm off; 3000 ppm is 5 cents of pitch)
pub(crate) const STEREO_MAX_PPM: f64 = 3000.0;

/// What one [`StereoPlayout::pull`] did
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Played {
    /// Output frames made from the queue
    pub got: usize,
    /// Silence in the output (priming, or an underrun's rest)
    pub zeros: usize,
    /// The queue ran dry after it had been primed
    pub underrun: bool,
    /// Queued frames dropped while playing: the queue was far over its
    /// target
    pub dropped: usize,
}

/// The A2DP sink tool's playout: silence until `prefill` frames are queued,
/// then the queue through a [`crate::clock::FractionalResampler`] whose step
/// a [`crate::clock::LevelControl`] takes from the queue level, so that the
/// level holds the prefill over a clock offset without dropping or
/// repeating a sample (each of which is an audible click). A burst over the
/// prefill when it primes is cut before anything plays (not counted). Only
/// far off does it still cut: an underrun primes again; a queue three
/// prefills full drops back to the prefill (both counted).
pub(crate) struct StereoPlayout {
    prefill: usize,
    primed: bool,
    resampler: crate::clock::FractionalResampler<2>,
    control: crate::clock::LevelControl,
}

impl StereoPlayout {
    pub fn new(rate: u32, prefill: usize) -> StereoPlayout {
        let prefill = prefill.max(1);
        StereoPlayout {
            prefill,
            primed: false,
            resampler: crate::clock::FractionalResampler::new(),
            control: crate::clock::LevelControl::new(rate, prefill, STEREO_MAX_PPM),
        }
    }

    /// Fills all of `out`
    pub fn pull(&mut self, queue: &mut rtrb::Consumer<StereoFrame>, out: &mut [StereoFrame]) -> Played {
        let mut r = Played::default();
        let mut level = queue.slots();
        if !self.primed {
            if level < self.prefill.max(out.len()) {
                out.fill([0, 0]);
                r.zeros = out.len();
                return r;
            }
            self.primed = true;
            self.resampler.reset();
            // A burst over the prefill (the first packets often come at
            // once) is cut while nothing plays yet: the playout starts at
            // its target instead of correcting the excess slowly
            if level > self.prefill {
                if let Ok(chunk) = queue.read_chunk(level - self.prefill) {
                    chunk.commit_all();
                }
                level = self.prefill;
            }
            self.control.restart(level);
        }
        if level > 3 * self.prefill {
            let n = level - self.prefill;
            if let Ok(chunk) = queue.read_chunk(n) {
                chunk.commit_all();
            }
            r.dropped = n;
            level = self.prefill;
            self.control.restart(level);
        }
        let step = self.control.update(level + self.resampler.held(), out.len());
        r.got = self.resampler.process(step, out, || queue.pop().ok());
        if r.got < out.len() {
            out[r.got..].fill([0, 0]);
            r.zeros = out.len() - r.got;
            r.underrun = true;
            self.primed = false;
        }
        r
    }

    /// [`pull`](Self::pull), counted in `shared`; neither blocks nor allocates
    fn feed(&mut self, queue: &mut rtrb::Consumer<StereoFrame>, shared: &Shared, out: &mut [StereoFrame]) {
        let r = self.pull(queue, out);
        shared.frames_written.fetch_add(r.got as u64, Ordering::Relaxed);
        shared.silence_frames.fetch_add(r.zeros as u64, Ordering::Relaxed);
        shared.underruns.fetch_add(u64::from(r.underrun), Ordering::Relaxed);
        shared.dropped.fetch_add(r.dropped as u64, Ordering::Relaxed);
        shared.queued.store(queue.slots() as u64, Ordering::Relaxed);
        shared.ratio_ppm.store(self.ppm().round() as i32, Ordering::Relaxed);
    }

    /// The clock correction in effect
    pub fn ppm(&self) -> f64 {
        self.control.ppm()
    }
}

/// [`StereoRenderer::open_paced_wav`]'s thread: every few ms, the frames the
/// system clock says are due go through the playout into the file
fn paced_wav_thread(
    mut file: std::io::BufWriter<std::fs::File>,
    rate: u32,
    prefill: usize,
    mut queue: rtrb::Consumer<StereoFrame>,
    shared: Arc<Shared>,
) {
    use std::io::{Seek, SeekFrom, Write};
    const PERIOD: usize = 480;
    let mut playout = StereoPlayout::new(rate, prefill);
    let mut out = vec![[0i16; 2]; PERIOD];
    let mut bytes = Vec::with_capacity(PERIOD * 4);
    let start = std::time::Instant::now();
    let mut written = 0u64;
    let result = (|| -> std::io::Result<()> {
        while !shared.stop.load(Ordering::Acquire) {
            let due = (start.elapsed().as_secs_f64() * f64::from(rate)) as u64;
            while written + PERIOD as u64 <= due {
                playout.feed(&mut queue, &shared, &mut out);
                bytes.clear();
                bytes.extend(out.iter().flat_map(|f| f.iter().flat_map(|s| s.to_le_bytes())));
                file.write_all(&bytes)?;
                written += PERIOD as u64;
            }
            thread::sleep(Duration::from_millis(5));
        }
        file.seek(SeekFrom::Start(0))?;
        file.write_all(&crate::wav::header(rate, 2, written * 2))?;
        file.flush()
    })();
    if let Err(e) = result {
        tracing::warn!(target: LOG_TARGET, "sink render: the paced WAV file failed: {e}");
        let _ = shared.end_error.set(e.to_string());
        shared.ended.store(true, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use dsp::mic_live::{MicDsp, MicSettings, Processor};

    use super::*;
    use crate::drift::Primed;

    /// The microphone's chain at 16 kHz, as voice-link hands it over
    fn mic(settings: &MicDsp) -> Processing {
        let mut p = Processor::new(settings.clone(), 16_000);
        Box::new(move |pcm| {
            p.process(pcm);
        })
    }

    /// A device that takes `period` frames per event at `speed` times the
    /// producer's clock, with a producer pushing `packet` frames on its
    /// own schedule (both driven from `wait_space`)
    struct FakeDevice {
        period: usize,
        speed: f64,
        producer: PcmProducer,
        packet: usize,
        /// Frames the producer owes
        credit: f64,
        /// What it pushes
        value: i16,
        written: Vec<i16>,
        events: usize,
        /// Producer silent for these events (a gap in the link)
        gap: std::ops::Range<usize>,
    }

    impl Endpoint for FakeDevice {
        fn wait_space(&mut self) -> Result<usize, RenderError> {
            self.events += 1;
            self.credit += self.period as f64 / self.speed;
            while self.credit >= self.packet as f64 {
                self.credit -= self.packet as f64;
                if !self.gap.contains(&self.events) {
                    let pkt = vec![self.value; self.packet];
                    self.producer.push(&pkt);
                }
            }
            Ok(self.period)
        }

        fn write(&mut self, frames: &[i16]) -> Result<(), RenderError> {
            assert!(frames.len() <= self.period);
            self.written.extend_from_slice(frames);
            Ok(())
        }
    }

    /// 16 kHz, 40 ms prefill, 10 ms device period, 7.5 ms link packets
    fn run(speed: f64, events: usize, gap: std::ops::Range<usize>) -> (FakeDevice, RenderStats) {
        let (producer, consumer) = pcm_channel(4000);
        let mut dev = FakeDevice {
            period: 160,
            speed,
            producer,
            packet: 120,
            credit: 0.0,
            value: 8192,
            written: Vec::new(),
            events: 0,
            gap,
        };
        let mut feeder = Feeder::new(16_000, 640, consumer);
        for _ in 0..events {
            feeder.step(&mut dev).unwrap();
        }
        let stats = feeder.counters.stats();
        (dev, stats)
    }

    #[test]
    fn prefill_comes_first_then_the_audio() {
        let (dev, s) = run(1.0, 500, 0..0);
        // Silence until 640 frames were queued (about 4 events)
        let lead = dev.written.iter().take_while(|&&x| x == 0).count();
        assert!((400..=800).contains(&lead), "lead {lead}");
        assert_eq!((s.underruns, s.overflow), (0, 0));
        // Faded in, then as it came
        assert!(dev.written[lead + 200..].iter().all(|&x| (x - 8192).abs() <= 1));
        let read = (s.frames_written + s.silence_frames) as usize;
        // The filter's reach, within a block
        assert!((500 * 160..=500 * 160 + 160).contains(&read), "{s:?}");
        // The queue holds about the prefill
        assert!((400..=900).contains(&s.queued), "queued {}", s.queued);
    }

    #[test]
    fn underrun_writes_silence_and_primes_again() {
        // The link delivers nothing for 20 events (200 ms)
        let (dev, s) = run(1.0, 300, 100..120);
        assert_eq!(s.underruns, 1, "{s:?}");
        // After the gap: silence until the prefill is back, then audio again
        assert!(dev.written[110 * 160..118 * 160].iter().all(|&x| x == 0));
        assert!(dev.written[dev.written.len() - 1600..].iter().all(|&x| (x - 8192).abs() <= 1));
    }

    // What it sounds like: voice_feed.rs
    #[test]
    fn the_speed_follows_a_faster_and_a_slower_device() {
        for speed in [1.002, 0.998] {
            // 60 s
            let (_, s) = run(speed, 6000, 0..0);
            assert_eq!((s.underruns, s.overflow, s.duplicated), (0, 0, 0), "speed {speed}: {s:?}");
            assert!(s.dropped <= 160, "speed {speed}: {s:?}");
            // The device is 2000 ppm fast: the voice is read that much slower
            let expected = ((1.0 / speed - 1.0) * 1e6) as i32;
            assert!((s.ratio_ppm - expected).abs() < 1000, "speed {speed}: {s:?}");
            assert!((400..=900).contains(&s.queued), "speed {speed}: {s:?}");
        }
    }

    fn frames(bytes: &[u8], channels: usize) -> Vec<Vec<i16>> {
        bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes(*b))
            .collect::<Vec<_>>()
            .chunks_exact(channels)
            .map(<[i16]>::to_vec)
            .collect()
    }

    #[test]
    fn stereo_gets_the_sample_on_both_sides() {
        let layout = Layout::for_device(2);
        assert_eq!(layout, Layout { channels: 2, targets: vec![0, 1] });
        let mut out = Vec::new();
        upmix(&[1, -2, i16::MAX], &layout, &mut out);
        assert_eq!(frames(&out, 2), vec![vec![1, 1], vec![-2, -2], vec![i16::MAX, i16::MAX]]);
    }

    #[test]
    fn surround_gets_it_on_the_front_pair_only() {
        // 7.1: FL FR FC LFE BL BR SL SR
        let layout = Layout::for_device(8);
        assert_eq!(layout.targets, vec![0, 1]);
        let mut out = Vec::new();
        upmix(&[7], &layout, &mut out);
        assert_eq!(frames(&out, 8), vec![vec![7, 7, 0, 0, 0, 0, 0, 0]]);
    }

    /// What a playout run made of a 1 kHz tone (amplitude 0.5) arriving at
    /// `ppm` off the device's clock, in bursts as from a radio link and the
    /// agent's ring (20 ms, every 9th one late by 40 ms), for `secs`
    #[derive(Debug)]
    struct DriftRun {
        /// Largest |x[n+1] - 2 x[n] + x[n-1]| from the first sound on (a
        /// click is a step far above the tone's own curvature)
        max_curvature: f64,
        /// Clicks: places where it is over the bound
        clicks: usize,
        /// Silent output frames after the first sound (underruns)
        gaps: usize,
        /// Mean queue level over the last third, and the prefill
        mean_level: f64,
        prefill: usize,
        dropped: usize,
        duplicated: usize,
    }

    const DRIFT_RATE: u32 = 48_000;
    const DRIFT_PREFILL: usize = 7200; // 150 ms, as the sink tool
    const DRIFT_PERIOD: usize = 480; // a 10 ms device period
    const TONE_AMP: f64 = 16_384.0;

    /// One run: `old` the drop / repeat control (Primed), else StereoPlayout
    fn drift_run(ppm: f64, secs: usize, old: bool) -> DriftRun {
        let (mut prod, mut cons) = rtrb::RingBuffer::<StereoFrame>::new(DRIFT_PREFILL * 6);
        let mut primed: Primed<StereoFrame> = Primed::new(DRIFT_RATE, DRIFT_PREFILL, DRIFT_PERIOD);
        let mut playout = StereoPlayout::new(DRIFT_RATE, DRIFT_PREFILL);
        let w = std::f64::consts::TAU * 1000.0 / f64::from(DRIFT_RATE);
        let (mut phase_n, mut owed, mut held) = (0u64, 0.0f64, 0usize);
        let mut out = vec![[0i16; 2]; DRIFT_PERIOD];
        let (mut prev, mut prev2) = (None::<f64>, None::<f64>);
        let (mut max_curvature, mut clicks, mut gaps, mut dropped, mut duplicated) = (0.0f64, 0, 0usize, 0, 0);
        // Samples since the first sound: the step from silence into the
        // tone (the same for both controls) is not a click of theirs
        let mut sounding = false;
        let mut since_sound = 0usize;
        let (mut level_sum, mut level_n) = (0.0, 0usize);
        let events = secs * 100;
        for e in 0..events {
            // Every 20 ms (two device periods) the frames the producer made
            // meanwhile arrive, every 9th delivery 40 ms late
            if e % 2 == 0 {
                // The first delivery brings 60 ms more at once, as the first
                // packets of a stream do
                owed += 2.0 * DRIFT_PERIOD as f64 * (1.0 + ppm * 1e-6) + if e == 0 { 2880.0 } else { 0.0 };
                let n = owed as usize;
                owed -= n as f64;
                held += n;
                if (e / 2) % 9 != 4 && (e / 2) % 9 != 5 {
                    for _ in 0..held {
                        let v = (TONE_AMP * (w * phase_n as f64).sin()) as i16;
                        phase_n += 1;
                        assert!(prod.push([v, v]).is_ok(), "the test queue is full");
                    }
                    held = 0;
                }
            }
            if e >= events * 2 / 3 {
                level_sum += cons.slots() as f64;
                level_n += 1;
            }
            if old {
                let r = primed.pull(&mut cons, &mut out);
                dropped += r.dropped;
                duplicated += r.duplicated;
            } else {
                dropped += playout.pull(&mut cons, &mut out).dropped;
            }
            for f in &out {
                let x = f64::from(f[0]);
                if sounding && f[0] == 0 && f[1] == 0 && prev == Some(0.0) {
                    gaps += 1;
                }
                if let (true, Some(p), Some(p2)) = (since_sound >= 2, prev, prev2) {
                    let c = (x - 2.0 * p + p2).abs();
                    max_curvature = max_curvature.max(c);
                    clicks += usize::from(c > curvature_bound());
                }
                sounding |= f[0] != 0;
                since_sound += usize::from(sounding);
                prev2 = prev;
                prev = Some(x);
            }
        }
        DriftRun {
            max_curvature,
            clicks,
            gaps,
            mean_level: level_sum / level_n as f64,
            prefill: DRIFT_PREFILL,
            dropped,
            duplicated,
        }
    }

    /// The tone's own largest curvature, with room for rounding and the
    /// interpolation's error
    fn curvature_bound() -> f64 {
        let w = std::f64::consts::TAU * 1000.0 / f64::from(DRIFT_RATE);
        TONE_AMP * w * w * 1.1 + 4.0
    }

    #[test]
    fn the_stereo_playout_follows_a_clock_offset_without_clicks() {
        for ppm in [100.0, -100.0, 1000.0, -1000.0] {
            let r = drift_run(ppm, 300, false);
            eprintln!("new, {ppm:+} ppm: {r:?} (bound {:.0})", curvature_bound());
            assert!(r.clicks == 0 && r.max_curvature <= curvature_bound(), "{ppm:+} ppm: a click: {r:?}");
            assert_eq!((r.gaps, r.dropped, r.duplicated), (0, 0, 0), "{ppm:+} ppm: {r:?}");
            // The level holds its target (the bursts move it by tens of ms;
            // its mean stays within 10 ms)
            assert!((r.mean_level - r.prefill as f64).abs() < 480.0, "{ppm:+} ppm: {r:?}");
        }
    }

    #[test]
    fn the_old_drop_and_repeat_control_clicks_on_the_same_input() {
        for ppm in [100.0, -100.0, 1000.0, -1000.0] {
            let r = drift_run(ppm, 300, true);
            eprintln!("old, {ppm:+} ppm: {r:?} (bound {:.0})", curvature_bound());
            assert!(r.clicks > 0, "{ppm:+} ppm: no click: {r:?}");
        }
    }

    #[test]
    fn the_stereo_playout_passes_the_input_unchanged_at_no_offset() {
        let (mut prod, mut cons) = rtrb::RingBuffer::<StereoFrame>::new(20_000);
        // Exactly the prefill queued
        let input: Vec<StereoFrame> = (0..7200).map(|i| [i as i16, -(i as i16)]).collect();
        for f in &input {
            prod.push(*f).unwrap();
        }
        let mut p = StereoPlayout::new(48_000, 7200);
        let mut out = vec![[0i16; 2]; 480];
        p.pull(&mut cons, &mut out);
        // Primed at the level of the prefill: no correction, the input as is
        assert_eq!(out, input[..480]);
        assert_eq!(p.ppm(), 0.0);
    }

    #[test]
    fn stereo_goes_to_the_front_pair_and_a_mono_device_gets_the_mean() {
        let mut out = Vec::new();
        place_stereo(&[[100, -100], [3, 5]], &Layout::for_device(4), &mut out);
        assert_eq!(frames(&out, 4), vec![vec![100, -100, 0, 0], vec![3, 5, 0, 0]]);
        place_stereo(&[[100, -100], [3, 5]], &Layout::mono(), &mut out);
        assert_eq!(frames(&out, 1), vec![vec![0], vec![4]]);
    }

    #[test]
    fn sixteen_channels_take_the_first_two() {
        // "CABLE In 16ch"
        let layout = Layout::for_device(16);
        assert_eq!(layout.targets, vec![0, 1]);
        let mut out = Vec::new();
        upmix(&[3, 4], &layout, &mut out);
        let f = frames(&out, 16);
        assert_eq!(f.len(), 2);
        assert_eq!(&f[1][..3], &[4, 4, 0]);
        assert!(f[1][2..].iter().all(|&s| s == 0));
    }

    #[test]
    fn mono_device_gets_its_one_channel() {
        assert_eq!(Layout::for_device(1), Layout { channels: 1, targets: vec![0] });
        assert_eq!(Layout::for_device(0), Layout { channels: 1, targets: vec![0] });
        assert_eq!(Layout::for_device(1), Layout::mono());
        let mut out = Vec::new();
        upmix(&[5, 6], &Layout::mono(), &mut out);
        assert_eq!(frames(&out, 1), vec![vec![5], vec![6]]);
    }

    #[test]
    fn a_stereo_push_queues_whole_frames_and_counts_the_rest() {
        let (queue, mut consumer) = rtrb::RingBuffer::<StereoFrame>::new(3);
        let mut p = StereoProducer { queue, shared: Arc::new(Shared::default()) };
        // A lone sample at the end is no frame
        assert_eq!(p.push(&[1, 2, 3, 4, 5]), 2);
        assert_eq!((p.queued(), p.shared.stats().overflow), (2, 0));
        assert_eq!(p.push(&[6, 7, 8, 9, 10, 11]), 1);
        assert_eq!((p.queued(), p.shared.stats().overflow), (3, 2));
        let mut out = [[0; 2]; 3];
        assert_eq!(pop_into(&mut consumer, &mut out), 3);
        assert_eq!(out, [[1, 2], [3, 4], [6, 7]]);
    }

    #[test]
    fn second_producer_is_detached() {
        let (p, c) = pcm_channel(10);
        let shared = c.shared.clone();
        drop(p);
        let mut detached = PcmProducer { queue: None, shared, tap: None, downstream: false, copy: None };
        assert_eq!(detached.push(&[1, 2, 3]), 0);
        assert_eq!(c.stats().overflow, 3);
    }

    #[test]
    fn a_copy_gets_what_is_pushed_raw_even_what_does_not_fit() {
        let (mut p, mut c) = pcm_channel(2);
        p.set_processing(mic(&MicDsp::new()));
        let copied = Arc::new(Mutex::new(Vec::new()));
        let into = copied.clone();
        p.set_copy(Box::new(move |pcm| into.lock().unwrap().extend_from_slice(pcm)));
        assert_eq!(p.push(&[1, 2, 3]), 2);
        assert_eq!(*copied.lock().unwrap(), [1, 2, 3]);
        let mut got = [0i16; 2];
        assert_eq!(c.pop(&mut got), 2);
    }

    #[test]
    fn the_render_thread_processes_what_it_writes_and_taps_it() {
        // 16 kHz, 10 ms device period, 7.5 ms link packets at full scale
        let (mut producer, consumer) = pcm_channel(4000);
        let settings = MicDsp::new();
        settings.set(MicSettings { gain_db: -6.0, ..Default::default() });
        let tap = crate::MicTap::new();
        producer.set_tap(tap.clone(), 16_000);
        producer.set_processing(mic(&settings));
        let mut dev = FakeDevice {
            period: 160,
            speed: 1.0,
            producer,
            packet: 120,
            credit: 0.0,
            value: i16::MAX,
            written: Vec::new(),
            events: 0,
            gap: 0..0,
        };
        let mut feeder = Feeder::new(16_000, 640, consumer);
        for _ in 0..600 {
            feeder.step(&mut dev).unwrap();
        }
        // The pushed values reach 32767; written at -6 dB they stay near
        // half (the denoiser's resamplers overshoot a few percent where
        // the ramp wraps from full scale back to 1, which the limiter's
        // ceiling does not reach at this level)
        let peak = dev.written.iter().map(|&s| i32::from(s).abs()).max().unwrap();
        assert!((16_300..=17_500).contains(&peak), "{peak}");
        // The tap heard the processed level, not what was pushed
        let level = tap.take_level();
        assert!((0.49..=0.54).contains(&level), "{level}");
    }

    #[test]
    fn processing_off_is_bit_identical() {
        let (mut p, mut c) = pcm_channel(4000);
        p.set_processing(mic(&MicDsp::new()));
        let input: Vec<i16> = (0..3000).map(|n| ((n * 7919) % 65_536 - 32_768) as i16).collect();
        for chunk in input.chunks(120) {
            assert_eq!(p.push(chunk), chunk.len());
        }
        let mut out = vec![0; input.len()];
        assert_eq!(c.pop(&mut out), input.len());
        assert_eq!(out, input);
    }

    #[test]
    fn processing_reaches_the_queue_and_the_tap_and_follows_changes() {
        let (mut p, mut c) = pcm_channel(16_000);
        let settings = MicDsp::new();
        let tap = crate::MicTap::new();
        p.set_processing(mic(&settings));
        p.set_tap(tap.clone(), 16_000);
        let tone: Vec<i16> = (0..1600)
            .map(|n| (2000.0 * (2.0 * std::f32::consts::PI * 300.0 * n as f32 / 16_000.0).sin()) as i16)
            .collect();
        let peak = |x: &[i16]| x.iter().map(|&s| i32::from(s).abs()).max().unwrap_or(0);
        let mut out = vec![0; tone.len()];
        for gain_db in [0.0, 12.0, -6.0] {
            settings.set(MicSettings { gain_db, ..Default::default() });
            // Twice: the first settles the gain ramp and the limiter's delay
            for _ in 0..2 {
                tap.take_level();
                for chunk in tone.chunks(120) {
                    p.push(chunk);
                }
                assert_eq!(c.pop(&mut out), tone.len());
            }
            let want = f64::from(peak(&tone)) * 10f64.powf(f64::from(gain_db) / 20.0);
            let got = f64::from(peak(&out[200..]));
            assert!((got / want - 1.0).abs() < 0.02, "{gain_db} dB: {got} for {want}");
            // The tap hears what the queue gets
            let level = f64::from(tap.take_level()) * 32768.0;
            assert!((level / want - 1.0).abs() < 0.02, "{gain_db} dB: tap {level} for {want}");
        }
    }

    #[test]
    fn handles_move_between_threads() {
        fn send<T: Send>() {}
        send::<Renderer>();
        send::<PcmProducer>();
        send::<PcmConsumer>();
        send::<RenderError>();
    }
}
