//! [`RenderHost`] through the session agent: a render channel read there
//! ([`RemoteRender`]) and the headset microphone's output played there
//! ([`AgentVoice`]).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use audio_capture::{Format, SampleFormat};
use audio_render::{PcmConsumer, PcmProducer};
use pcm_link::Writer;

use super::{
    GROUP, Inner, RENDER_RING_BYTES, RenderChannel, RenderHost, RenderStats, RenderTarget, Request, Voice, VoiceOutput,
    lock,
};
use crate::hub::{ChannelState, Hub};
use crate::peer::Asked;
use crate::wire::{decode_reply, to_body};
use crate::{HostError, RemoteHost};

impl RenderHost for RemoteHost {
    fn open_render(&self, format: Format, target: RenderTarget) -> Result<RenderChannel, HostError> {
        open_remote(self.hub(), format, target)
    }

    fn open_voice(&self, target: &RenderTarget, rate: u32) -> Result<VoiceOutput, String> {
        AgentVoice::open(self.hub(), target, rate).map(|a| VoiceOutput(Voice::Agent(a)))
    }
}

fn open_remote(hub: &Arc<Hub>, format: Format, target: RenderTarget) -> Result<RenderChannel, HostError> {
    // The channel is made for the agent the request goes to (in service
    // mode: handles duplicated into that agent)
    let (_, agent, id, link) = hub.request_with_link(GROUP, RENDER_RING_BYTES, |channel, name| {
        to_body(&Request::Open { channel, name, format, target })
    })?;
    let lost = Arc::new(AtomicBool::new(false));
    let state = Arc::new(ChannelState { generation: agent.generation, lost: lost.clone(), link: link.clone() });
    hub.register_channel(&state);
    tracing::debug!("render: channel {id} opened");
    Ok(RenderChannel {
        writer: Writer::new(link),
        format,
        lost,
        inner: Inner::Remote(RemoteRender { hub: hub.clone(), id, state, closed: false }),
    })
}

/// The agent's side of a channel, as the core reaches it. Dropping it closes
/// the channel without waiting.
pub(super) struct RemoteRender {
    hub: Arc<Hub>,
    id: u64,
    state: Arc<ChannelState>,
    /// [`RemoteRender::close`] sent the close already
    closed: bool,
}

impl RemoteRender {
    pub(super) fn request_timeout(&self) -> Duration {
        self.hub.request_timeout()
    }

    fn lost(&self) -> bool {
        self.state.lost.load(Ordering::Acquire)
    }

    pub(super) fn stats_within(&self, timeout: Duration) -> Result<RenderStats, HostError> {
        if self.lost() {
            return Err(HostError::AgentLost);
        }
        let request = Request::Stats { channel: self.id };
        let (reply, agent) = self.hub.request_on(GROUP, to_body(&request), timeout)?;
        if agent.generation != self.state.generation {
            return Err(HostError::AgentLost);
        }
        decode_reply(reply)
    }

    /// Asks for the counters without waiting for them
    fn ask_stats(&self) -> Result<Asked, HostError> {
        self.hub.ask(self.state.generation, GROUP, to_body(&Request::Stats { channel: self.id }))
    }

    pub(super) fn close(&mut self, timeout: Duration) {
        if self.lost() {
            return;
        }
        self.closed = true;
        let request = to_body(&Request::Close { channel: self.id });
        if self.hub.agent().is_some_and(|a| a.generation == self.state.generation)
            && let Err(e) = self.hub.request_on(GROUP, request, timeout)
        {
            tracing::debug!("render: channel {} not closed in time ({e})", self.id);
        }
    }
}

impl Drop for RemoteRender {
    fn drop(&mut self) {
        if !self.closed {
            self.hub.notify(self.state.generation, GROUP, to_body(&Request::Close { channel: self.id }));
        }
    }
}

/// The core's queue in front of the agent: room for the time an agent
/// takes to answer and for the thread's rounds
const VOICE_QUEUE_MS: usize = 200;
/// How often the thread moves the queue into the channel
const PUMP_EVERY: Duration = Duration::from_millis(5);
/// How often it asks for the renderer's counters, and how long it waits for
/// them once nothing is played any more (never while the queue fills)
const STATS_EVERY: Duration = Duration::from_secs(1);
const STATS_TIMEOUT: Duration = Duration::from_millis(250);
/// After a lost agent: between tries to open the output again, and how
/// long each try waits for an agent (so a stop is seen soon)
const REOPEN_EVERY: Duration = Duration::from_secs(1);
const REOPEN_WAIT: Duration = Duration::from_millis(500);
/// How long the end waits for the agent to finish the output
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Default)]
pub(super) struct VoiceShared {
    stop: AtomicBool,
    pub(super) ended: OnceLock<String>,
    pub(super) stats: Mutex<audio_render::RenderStats>,
    reopened: AtomicU64,
}

/// The microphone output in the session agent
pub(super) struct AgentVoice {
    pub(super) shared: Arc<VoiceShared>,
    pub(super) producer: Option<PcmProducer>,
    /// An endpoint (with counters), not a file
    pub(super) endpoint: bool,
    thread: Option<JoinHandle<()>>,
}

/// Errors worth another try with the next agent
fn retryable(e: &HostError) -> bool {
    matches!(e, HostError::AgentLost | HostError::NoAgent | HostError::Timeout)
}

/// The text for the log of a failed open: the output's own error (the
/// failure's detail), as the in-process output words it
fn open_error(e: &HostError) -> String {
    match e {
        HostError::Remote(w) => w.detail_as::<String>().unwrap_or_else(|| w.message.clone()),
        other => other.to_string(),
    }
}

impl AgentVoice {
    fn open(hub: &Arc<Hub>, target: &RenderTarget, rate: u32) -> Result<AgentVoice, String> {
        if rate == 0 || matches!(target, RenderTarget::Discard) {
            return Err("not a microphone output".into());
        }
        let target = match target {
            // The agent's working directory may be another
            RenderTarget::Wav { path } => {
                RenderTarget::Wav { path: std::path::absolute(path).unwrap_or_else(|_| path.clone()) }
            }
            other => other.clone(),
        };
        let format = Format { sample_rate: rate, channels: 1, sample_format: SampleFormat::I16 };
        let channel = open_remote(hub, format, target.clone()).map_err(|e| open_error(&e))?;
        let (producer, queue) = audio_render::pcm_channel((rate as usize * VOICE_QUEUE_MS / 1000).max(1));
        let shared = Arc::new(VoiceShared::default());
        let endpoint = matches!(target, RenderTarget::Endpoint { .. });
        let now = Instant::now();
        let pump = Pump {
            hub: hub.clone(),
            target,
            format,
            queue,
            channel: Some(channel),
            shared: shared.clone(),
            base: audio_render::RenderStats::default(),
            current: audio_render::RenderStats::default(),
            refused: 0,
            discarded: 0,
            next_stats: now + STATS_EVERY,
            asked: None,
            next_open: now,
            buf: vec![0; (rate as usize / 10).max(1)],
            bytes: Vec::new(),
        };
        let (running, runs) = std::sync::mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("voice-agent-render".into())
            .spawn(move || {
                // It carries audio: on a busy PC, a thread of normal priority
                // comes back later than the queue lasts
                let _priority = audio_capture::register_mmcss();
                let _ = running.send(());
                pump.run();
            })
            .map_err(|e| format!("cannot start the render thread: {e}"))?;
        // Until then it may be as late as any other: nothing is queued before.
        // Not for ever: a priority that never comes is no reason for no voice
        let _ = runs.recv_timeout(Duration::from_secs(1));
        tracing::info!("voice render: the microphone output runs in the session agent ({rate} Hz)");
        Ok(AgentVoice { shared, producer: Some(producer), endpoint, thread: Some(thread) })
    }
}

impl Drop for AgentVoice {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// The thread between the core's queue and the agent's channel
struct Pump {
    hub: Arc<Hub>,
    target: RenderTarget,
    format: Format,
    /// Read here: the microphone's processing and tap run on what is read
    queue: PcmConsumer,
    channel: Option<RenderChannel>,
    shared: Arc<VoiceShared>,
    /// The counters of the channels before this one, and of this one
    base: audio_render::RenderStats,
    current: audio_render::RenderStats,
    /// Frames the ring had no room for, and frames read while no agent
    /// rendered them
    refused: u64,
    discarded: u64,
    next_stats: Instant,
    /// The counters asked for and not answered yet
    asked: Option<Asked>,
    next_open: Instant,
    buf: Vec<i16>,
    bytes: Vec<u8>,
}

fn add(a: audio_render::RenderStats, b: audio_render::RenderStats) -> audio_render::RenderStats {
    audio_render::RenderStats {
        frames_written: a.frames_written + b.frames_written,
        silence_frames: a.silence_frames + b.silence_frames,
        underruns: a.underruns + b.underruns,
        overflow: a.overflow + b.overflow,
        dropped: a.dropped + b.dropped,
        duplicated: a.duplicated + b.duplicated,
        queued: b.queued,
        ratio_ppm: b.ratio_ppm,
    }
}

impl Pump {
    fn run(mut self) {
        loop {
            let stopping = self.shared.stop.load(Ordering::Acquire);
            self.forward();
            if stopping {
                break;
            }
            self.check();
            std::thread::sleep(PUMP_EVERY);
        }
        if let Some(ch) = self.channel.take() {
            if !ch.lost() {
                self.last_stats(&ch);
            }
            ch.close(CLOSE_TIMEOUT);
        }
        self.publish();
        let s = *lock(&self.shared.stats);
        tracing::debug!(
            "voice render: in the session agent: {} frames, {} underruns, {} overflow, {} reopen(s)",
            s.frames_written,
            s.underruns,
            s.overflow,
            self.shared.reopened.load(Ordering::Relaxed)
        );
    }

    /// Everything queued into the channel (or counted, with none)
    fn forward(&mut self) {
        loop {
            let n = self.queue.pop(&mut self.buf);
            if n == 0 {
                return;
            }
            match &mut self.channel {
                Some(ch) if !ch.lost() => {
                    self.bytes.clear();
                    self.bytes.extend(self.buf[..n].iter().flat_map(|s| s.to_le_bytes()));
                    if !ch.push(&self.bytes) {
                        self.refused += n as u64;
                    }
                }
                _ => self.discarded += n as u64,
            }
            if n < self.buf.len() {
                return;
            }
        }
    }

    /// The renderer's counters into `current`, waited for: at the end only
    fn last_stats(&mut self, ch: &RenderChannel) {
        if let Ok(s) = ch.stats_within(STATS_TIMEOUT) {
            self.take_stats(s);
        }
    }

    fn take_stats(&mut self, s: RenderStats) {
        if let Some(o) = s.output {
            self.current = o.into();
        }
    }

    /// Asks for the renderer's counters now and then, and takes them once
    /// they are there. The agent may be busy (it opens another output) for
    /// longer than the queue lasts: the microphone does not wait for it.
    fn poll_stats(&mut self, ch: &RenderChannel, now: Instant) {
        if let Some(answer) = self.asked.as_ref().map(Asked::answer) {
            let Some(answer) = answer else { return };
            self.asked = None;
            if let Ok(s) = answer.and_then(decode_reply) {
                self.take_stats(s);
            }
        }
        if now >= self.next_stats
            && let Inner::Remote(r) = &ch.inner
        {
            self.next_stats = now + STATS_EVERY;
            self.asked = r.ask_stats().ok();
        }
    }

    fn check(&mut self) {
        let now = Instant::now();
        if let Some(ch) = self.channel.take() {
            if ch.lost() {
                self.base = add(self.base, self.current);
                self.current = audio_render::RenderStats::default();
                self.asked = None;
                self.next_open = now;
                tracing::warn!("voice render: the session agent was lost, opening the microphone output again");
            } else {
                if ch.ended() && self.shared.ended.get().is_none() {
                    let why = ch.stats_within(STATS_TIMEOUT).ok().and_then(|s| s.end_error);
                    let _ = self.shared.ended.set(why.unwrap_or_else(|| "the microphone output ended".into()));
                } else {
                    self.poll_stats(&ch, now);
                }
                self.channel = Some(ch);
            }
        }
        if self.channel.is_none() && self.shared.ended.get().is_none() && now >= self.next_open {
            self.reopen();
        }
        self.publish();
    }

    fn reopen(&mut self) {
        // No agent yet: the next round waits again (the wait paces it)
        if self.hub.wait_agent(REOPEN_WAIT).is_none() {
            return;
        }
        self.next_open = Instant::now() + REOPEN_EVERY;
        match open_remote(&self.hub, self.format, self.target.clone()) {
            Ok(ch) => {
                // What queued while no agent rendered is stale: the new
                // renderer starts from now
                loop {
                    let n = self.queue.pop(&mut self.buf);
                    self.discarded += n as u64;
                    if n < self.buf.len() {
                        break;
                    }
                }
                self.channel = Some(ch);
                let n = self.shared.reopened.fetch_add(1, Ordering::Relaxed) + 1;
                tracing::info!(
                    "voice render: the microphone output runs again in the session agent ({n} reopen(s), {} \
                     frames lost)",
                    self.discarded
                );
            }
            Err(e) if retryable(&e) => tracing::debug!("voice render: opening again failed ({e}), trying again"),
            Err(e) => {
                tracing::warn!("voice render: the microphone output does not open again");
                let _ = self.shared.ended.set(open_error(&e));
            }
        }
    }

    fn publish(&mut self) {
        let mut s = add(self.base, self.current);
        s.overflow += self.queue.stats().overflow + self.refused + self.discarded;
        *lock(&self.shared.stats) = s;
    }
}
