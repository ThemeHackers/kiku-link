//! Group `render`: PCM from the core to a renderer (core to agent), e.g.
//! the headset microphone's voice played to a Windows output. The core
//! creates each channel's ring and writes into it ([`RenderChannel::push`]
//! never blocks: an audio thread may call it); the renderer reads it
//! ([`renderer::Renderer`]), in the agent or, with the
//! local host, on a thread of this process.
//!
//! Targets: [`RenderTarget::Discard`] (reads and counts: the transport's
//! tests), [`RenderTarget::Endpoint`] (a Windows render endpoint through
//! `audio_render`'s renderer: WASAPI, prefill, drift control, all beside the
//! device) and [`RenderTarget::Wav`] (a WAV file: the developer CLI and the
//! emulator tests).
//!
//! The headset microphone opens its output with [`open_voice`]
//! ([`VoiceOutput`]). With the local host that is `audio_render`'s renderer or
//! WAV writer in this process, as before the agent existed. With the agent
//! the decoded PCM still goes into a `audio_render` queue (the BTstack or
//! decode thread pushes without waiting), and a thread of the core
//! ("voice-agent-render") reads it, runs the microphone's processing and
//! tap there, and writes it into a render channel; when the agent is lost
//! that thread opens the channel again through the next agent.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use audio_capture::{Format, Link};
use audio_render::PcmProducer;
use pcm_link::{Kind, LOST_UNKNOWN, Stat, Writer};
use serde::{Deserialize, Serialize};

#[cfg(target_os = "linux")]
use crate::own_microphone;
use crate::{HostError, LocalHost};

#[cfg(windows)]
mod remote;
pub(crate) mod renderer;

use renderer::Renderer;

pub const GROUP: &str = "render";

/// A render channel's ring: 1.3 s of 48 kHz float stereo
pub const RENDER_RING_BYTES: usize = 256 << 10;

/// Where a render channel's PCM goes
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RenderTarget {
    /// Read and counted, played nowhere
    Discard,
    /// A Windows render endpoint (`device_id` empty: the default output),
    /// mono or stereo 16-bit PCM: silence until `prefill_ms` is queued and
    /// on an underrun, a drift control against the device's clock
    Endpoint { device_id: String, prefill_ms: u32 },
    /// A mono or stereo 16-bit WAV file, created (truncated) at open
    Wav { path: PathBuf },
    /// A stereo 16-bit WAV file written as an endpoint would play it: paced
    /// by the system clock, with the prefill and the clock correction (the
    /// A2DP sink tool's tests)
    PacedWav { path: PathBuf, prefill_ms: u32 },
    /// A test signal (its text form) generated beside the Windows render
    /// endpoint `device_id` (empty: the default output) at its mix rate:
    /// the channel's PCM is not played (the measurements' second output)
    Signal { device_id: String, signal: String },
}

/// The counters of an [`RenderTarget::Endpoint`]'s renderer
/// (`audio_render::RenderStats`)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputStats {
    pub frames_written: u64,
    pub silence_frames: u64,
    pub underruns: u64,
    pub overflow: u64,
    pub dropped: u64,
    pub duplicated: u64,
    pub queued: u64,
    /// The stereo render's clock correction in effect (ppm); 0 for mono
    #[serde(default)]
    pub ratio_ppm: i32,
}

impl From<audio_render::RenderStats> for OutputStats {
    fn from(s: audio_render::RenderStats) -> OutputStats {
        OutputStats {
            frames_written: s.frames_written,
            silence_frames: s.silence_frames,
            underruns: s.underruns,
            overflow: s.overflow,
            dropped: s.dropped,
            duplicated: s.duplicated,
            queued: s.queued,
            ratio_ppm: s.ratio_ppm,
        }
    }
}

impl From<OutputStats> for audio_render::RenderStats {
    fn from(s: OutputStats) -> audio_render::RenderStats {
        audio_render::RenderStats {
            frames_written: s.frames_written,
            silence_frames: s.silence_frames,
            underruns: s.underruns,
            overflow: s.overflow,
            dropped: s.dropped,
            duplicated: s.duplicated,
            queued: s.queued,
            ratio_ppm: s.ratio_ppm,
        }
    }
}

/// What a renderer read so far
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenderStats {
    pub records: u64,
    pub frames: u64,
    pub silence_frames: u64,
    pub discontinuities: u64,
    /// Frames lost in those discontinuities, where known
    pub lost_frames: u64,
    /// FNV-1a over the audio bytes in order
    pub checksum: u64,
    /// The output's own counters, when it has them (an endpoint)
    #[serde(default)]
    pub output: Option<OutputStats>,
    /// Why the output ended, once it did ([`RenderChannel::ended`])
    #[serde(default)]
    pub end_error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    /// Starts rendering the channel `name` (created by the core). Reply:
    /// null, or a failure with the output's full error text as its detail
    Open { channel: u64, name: String, format: Format, target: RenderTarget },
    /// Reply: [`RenderStats`]
    Stats { channel: u64 },
    /// Stops and closes a channel (sent without waiting, or waited for to
    /// know a file is finished). Reply: null
    Close { channel: u64 },
}

pub trait RenderHost {
    /// Opens a render channel of `format` to `target`. Blocks until the
    /// renderer runs: not for an audio thread (pushing is).
    fn open_render(&self, format: Format, target: RenderTarget) -> Result<RenderChannel, HostError>;

    /// Opens the headset microphone's output `target` (an endpoint or a
    /// WAV file) for mono 16-bit PCM at `rate` Hz. Err: the error text for
    /// the log (the output's own, as `audio_render` words it). Blocks until
    /// the output runs: not for the BTstack or an audio thread.
    fn open_voice(&self, target: &RenderTarget, rate: u32) -> Result<VoiceOutput, String>;
}

/// Opens a render channel with this process's host
pub fn open_render(format: Format, target: RenderTarget) -> Result<RenderChannel, HostError> {
    crate::host().open_render(format, target)
}

/// Opens the headset microphone's output with this process's host
pub fn open_voice(target: &RenderTarget, rate: u32) -> Result<VoiceOutput, String> {
    crate::host().open_voice(target, rate)
}

/// A local channel's ring
#[cfg(windows)]
fn local_link() -> std::io::Result<Arc<Link>> {
    let (_, name) = crate::hub::new_channel();
    Link::create(&name, RENDER_RING_BYTES)
}

/// A local channel's ring: both ends are in this process, so it needs no
/// name (which only Windows has so far)
#[cfg(not(windows))]
fn local_link() -> std::io::Result<Arc<Link>> {
    Ok(Link::in_process(RENDER_RING_BYTES))
}

impl RenderHost for LocalHost {
    fn open_render(&self, format: Format, target: RenderTarget) -> Result<RenderChannel, HostError> {
        let link = local_link().map_err(|e| HostError::Protocol(format!("ring: {e}")))?;
        let renderer = Renderer::start(link.clone(), format, &target).map_err(|e| HostError::Protocol(e.full))?;
        Ok(RenderChannel {
            writer: Writer::new(link),
            format,
            lost: Arc::new(AtomicBool::new(false)),
            inner: Inner::Local(renderer),
        })
    }

    fn open_voice(&self, target: &RenderTarget, rate: u32) -> Result<VoiceOutput, String> {
        match target {
            #[cfg(target_os = "linux")]
            RenderTarget::Endpoint { device_id, prefill_ms } if own_microphone::is_own(device_id) => {
                own_microphone::Voice::open(rate, *prefill_ms).map(|v| VoiceOutput(Voice::Own(v)))
            }
            RenderTarget::Endpoint { device_id, prefill_ms } => {
                audio_render::Renderer::open(device_id, rate, *prefill_ms)
                    .map(|r| VoiceOutput(Voice::Device(r)))
                    .map_err(|e| e.to_string())
            }
            RenderTarget::Wav { path } => audio_render::WavSink::create(path, rate)
                .map(|w| VoiceOutput(Voice::Wav(w)))
                .map_err(|e| format!("{}: {e}", path.display())),
            RenderTarget::Discard | RenderTarget::Signal { .. } | RenderTarget::PacedWav { .. } => {
                Err("not a microphone output".into())
            }
        }
    }
}

enum Inner {
    Local(Renderer),
    #[cfg(windows)]
    Remote(remote::RemoteRender),
}

/// The core's end of a render channel. Dropping it closes the channel.
pub struct RenderChannel {
    writer: Writer,
    format: Format,
    lost: Arc<AtomicBool>,
    inner: Inner,
}

impl std::fmt::Debug for RenderChannel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RenderChannel").field("format", &self.format).field("lost", &self.lost()).finish()
    }
}

impl RenderChannel {
    pub fn format(&self) -> Format {
        self.format
    }

    /// Queues interleaved frames of [`RenderChannel::format`]. Never blocks
    /// or allocates; false (the frames dropped and counted) when the ring
    /// is full or the renderer is gone.
    pub fn push(&mut self, data: &[u8]) -> bool {
        let frames = data.len() / self.format.bytes_per_frame().max(1);
        !self.lost() && self.writer.push(Kind::Audio, frames as u32, 0, data)
    }

    /// Queues `frames` frames of silence
    pub fn push_silence(&mut self, frames: u32) -> bool {
        !self.lost() && self.writer.push(Kind::Silence, frames, 0, &[])
    }

    /// Marks a gap in what was pushed (`lost`: its frames, when known)
    pub fn push_discontinuity(&mut self, lost: Option<u64>) -> bool {
        !self.lost() && self.writer.push(Kind::Discontinuity, 0, lost.unwrap_or(LOST_UNKNOWN), &[])
    }

    /// The agent that rendered it went away: nothing pushed plays any more.
    /// Open a new channel (it goes to the next agent).
    pub fn lost(&self) -> bool {
        self.lost.load(Ordering::Acquire)
    }

    /// The renderer stopped by itself (its output went); why:
    /// [`RenderStats::end_error`]
    pub fn ended(&self) -> bool {
        self.writer.link().stat(Stat::EndCode).load(Ordering::Acquire) != 0
    }

    /// Records the ring had no room for
    pub fn dropped(&self) -> u64 {
        self.writer.link().stat(Stat::DroppedRecords).load(Ordering::Relaxed)
    }

    /// What the renderer read so far (a request to the agent: not for an
    /// audio thread)
    pub fn stats(&self) -> Result<RenderStats, HostError> {
        match &self.inner {
            Inner::Local(_) => self.stats_within(Duration::ZERO),
            #[cfg(windows)]
            Inner::Remote(r) => self.stats_within(r.request_timeout()),
        }
    }

    /// [`RenderChannel::stats`], waiting at most `timeout` for the agent
    pub fn stats_within(&self, timeout: Duration) -> Result<RenderStats, HostError> {
        match &self.inner {
            Inner::Local(r) => {
                // In this process: nothing to wait for
                let _ = timeout;
                Ok(r.stats())
            }
            #[cfg(windows)]
            Inner::Remote(r) => r.stats_within(timeout),
        }
    }

    /// Closes the channel and waits up to `timeout` until the renderer has
    /// read everything pushed and stopped (a WAV file is then complete).
    /// Dropping it closes without waiting.
    pub fn close(mut self, timeout: Duration) {
        match &mut self.inner {
            Inner::Local(_) => {
                // Its drop, right after this, waits for the thread
                let _ = timeout;
            }
            #[cfg(windows)]
            Inner::Remote(r) => r.close(timeout),
        }
    }
}

/// The headset microphone's output ([`open_voice`]): mono 16-bit PCM at
/// the voice rate pushed through its [`PcmProducer`]
pub struct VoiceOutput(Voice);

enum Voice {
    /// In this process: the renderer (prefill, drift control)
    Device(audio_render::Renderer),
    /// In this process: the WAV writer
    Wav(audio_render::WavSink),
    /// BlueCaster's own microphone
    #[cfg(target_os = "linux")]
    Own(own_microphone::Voice),
    /// In the session agent, fed from here
    #[cfg(windows)]
    Agent(remote::AgentVoice),
}

/// An output the caller opened itself, in this process
impl From<audio_render::Renderer> for VoiceOutput {
    fn from(renderer: audio_render::Renderer) -> VoiceOutput {
        VoiceOutput(Voice::Device(renderer))
    }
}

impl std::fmt::Debug for VoiceOutput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let kind = match &self.0 {
            Voice::Device(_) => "device",
            Voice::Wav(_) => "wav",
            #[cfg(target_os = "linux")]
            Voice::Own(_) => "own microphone",
            #[cfg(windows)]
            Voice::Agent(_) => "agent",
        };
        f.debug_struct("VoiceOutput").field("kind", &kind).finish()
    }
}

impl VoiceOutput {
    /// Its producer: lock-free, for the BTstack or a decode thread (once;
    /// later calls get one that only counts or None, as the output's own)
    pub fn producer(&mut self) -> Option<PcmProducer> {
        match &mut self.0 {
            Voice::Device(r) => Some(r.producer()),
            Voice::Wav(w) => w.producer(),
            #[cfg(target_os = "linux")]
            Voice::Own(v) => v.producer(),
            #[cfg(windows)]
            Voice::Agent(a) => a.producer.take(),
        }
    }

    /// The output went away or failed (the device removed, a session agent
    /// that cannot open it again): why. Does not wait.
    pub fn ended(&self) -> Option<String> {
        match &self.0 {
            Voice::Device(r) if r.ended() => Some(r.end_error().unwrap_or("ended").to_string()),
            #[cfg(target_os = "linux")]
            Voice::Own(v) => v.ended(),
            #[cfg(windows)]
            Voice::Agent(a) => a.shared.ended.get().cloned(),
            _ => None,
        }
    }

    /// The renderer's counters (None: a file). In the agent: as last read
    /// (about once a second), over every agent that rendered it, with
    /// what could not be handed to an agent counted as overflow. Does not
    /// wait.
    pub fn stats(&self) -> Option<audio_render::RenderStats> {
        match &self.0 {
            Voice::Device(r) => Some(r.stats()),
            Voice::Wav(_) => None,
            #[cfg(target_os = "linux")]
            Voice::Own(v) => Some(v.stats()),
            #[cfg(windows)]
            Voice::Agent(a) => a.endpoint.then(|| *lock(&a.shared.stats)),
        }
    }

    /// Rendered in the session agent
    pub fn in_agent(&self) -> bool {
        match &self.0 {
            Voice::Device(_) | Voice::Wav(_) => false,
            #[cfg(target_os = "linux")]
            Voice::Own(_) => false,
            #[cfg(windows)]
            Voice::Agent(_) => true,
        }
    }
}

#[cfg(windows)]
fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
