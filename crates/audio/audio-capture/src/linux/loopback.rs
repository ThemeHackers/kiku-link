//! PipeWire capture: what an output device plays (the default one or a chosen
//! one), what plays to BlueCaster's own output device, what one app plays, or
//! an input device as it is.
//!
//! [`Opened::open`] settles the format. Nothing is opened until
//! [`Opened::start`], whose thread connects to PipeWire, owns the stream and
//! runs PipeWire's loop. The audio comes on PipeWire's own real-time thread,
//! and the sink is called from there ([`crate::packets`]). The capture thread
//! only fills silence and watches for the end.
//!
//! - The default output device: the stream names no device, so the session
//!   manager moves it along when the default changes. The capture goes on,
//!   which differs from Windows.
//! - A chosen device: the stream stays with it, and the capture ends with
//!   [`EndReason::DeviceInvalidated`] when the device goes away.
//! - BlueCaster's own device ([`OWN_DEVICE`]): the stream is the device. Apps
//!   play to it, nothing is heard, and it goes away with the stream, also
//!   when BlueCaster crashes.
//! - An app: its streams are linked to the capture stream ([`crate::links`])
//!   and keep playing where they are. Its volume is in the audio, the
//!   device's is not. The capture ends with [`EndReason::ProcessExited`].
//!
//! PipeWire converts to the rate and channels asked for. The samples are
//! always 32-bit float. An output device is recorded before its volume and
//! mute, so muted speakers do not silence the capture. The volume of
//! BlueCaster's own device is in its audio.
//!
//! `raw` changes nothing: PipeWire has no processing of its own on an input.

use std::cell::{Cell, RefCell};
use std::io::Cursor;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use audio_devices::{CaptureNode, OWN_DEVICE, OWN_DEVICE_NAME, capture_node, input_node};
use pipewire::context::ContextRc;
use pipewire::main_loop::MainLoopRc;
use pipewire::properties::PropertiesBox;
use pipewire::spa::param::ParamType;
use pipewire::spa::param::audio::{AudioFormat, AudioInfoRaw};
use pipewire::spa::pod::serialize::PodSerializer;
use pipewire::spa::pod::{Object, Pod, Value};
use pipewire::spa::sys as spa;
use pipewire::spa::utils::{Direction, SpaTypes};
use pipewire::stream::{Stream, StreamBox, StreamFlags, StreamState};

use crate::apps;
use crate::format::{DEFAULT_RATE, STEREO_MASK};
use crate::links::{self, Links};
use crate::packets::{Packets, StreamShape};
use crate::silence::silence_threshold;
use crate::target::Target;
use crate::{CaptureError, CaptureOptions, EndReason, Format, SampleFormat, Shared, Sink};

/// How long `start` waits for PipeWire
const START_TIMEOUT: Duration = Duration::from_secs(5);
/// How often the capture thread looks for the end and fills silence
const WAKE: Duration = Duration::from_millis(10);
/// Every how many wakes it looks for new streams of the app, and whether the
/// app still runs
const LINK_TICKS: u32 = 5;
const EXIT_TICKS: u32 = 25;
/// The packet asked for, in frames at [`LATENCY_RATE`]: about 10 ms, the
/// period of a capture on Windows. PipeWire's default is twice that.
const PACKET_FRAMES: u32 = 512;
/// The same with `low_latency`
const LOW_LATENCY_FRAMES: u32 = 128;
const LATENCY_RATE: u32 = 48_000;
/// PipeWire's largest quantum: the buffer for a packet does not grow
const MAX_PACKET_FRAMES: usize = 8192;
/// The core object's ID in PipeWire's error events
const CORE_ID: u32 = 0;
/// The connection to PipeWire is gone (EPIPE)
const CONNECTION_LOST: i32 = -32;

/// The speakers a capture asks for: dwChannelMask bit -> PipeWire's channel
const SPEAKERS: [(u32, u32); 11] = [
    (0x1, spa::SPA_AUDIO_CHANNEL_FL),
    (0x2, spa::SPA_AUDIO_CHANNEL_FR),
    (0x4, spa::SPA_AUDIO_CHANNEL_FC),
    (0x8, spa::SPA_AUDIO_CHANNEL_LFE),
    (0x10, spa::SPA_AUDIO_CHANNEL_RL),
    (0x20, spa::SPA_AUDIO_CHANNEL_RR),
    (0x40, spa::SPA_AUDIO_CHANNEL_FLC),
    (0x80, spa::SPA_AUDIO_CHANNEL_FRC),
    (0x100, spa::SPA_AUDIO_CHANNEL_RC),
    (0x200, spa::SPA_AUDIO_CHANNEL_SL),
    (0x400, spa::SPA_AUDIO_CHANNEL_SR),
];

/// What the stream is
#[derive(Clone, Debug, PartialEq, Eq)]
enum Kind {
    /// Records the default output device, whichever it is
    DefaultOutput,
    Output(String),
    Input(String),
    /// Is BlueCaster's own output device
    OwnDevice,
    /// Every stream of the app that this process belongs to
    App {
        process: u32,
        key: String,
    },
}

/// A device that is ready to be captured
pub(crate) struct Opened {
    pub format: Format,
    /// The speakers of the interleaved channels (as on Windows:
    /// WAVEFORMATEXTENSIBLE dwChannelMask)
    pub channel_mask: u32,
    kind: Kind,
    packet_frames: u32,
    options: CaptureOptions,
}

impl Opened {
    pub fn open(target: Target, options: &CaptureOptions) -> Result<Opened, CaptureError> {
        let stereo = CaptureNode { channels: 2, mask: STEREO_MASK, least_quantum: 0 };
        let (kind, node) = match target {
            Target::Device(None) => (Kind::DefaultOutput, capture_node(None)?),
            Target::Device(Some(id)) if id == OWN_DEVICE => (Kind::OwnDevice, capture_node(Some(&id))?),
            Target::Device(Some(id)) => {
                let node = capture_node(Some(&id))?;
                (Kind::Output(id), node)
            }
            Target::Input(id) => {
                let node = input_node(&id)?;
                (Kind::Input(id), node)
            }
            Target::Process(process) => {
                let key = apps::program_of(process).ok_or(CaptureError::ProcessNotFound(process))?.to_lowercase();
                (Kind::App { process, key }, stereo)
            }
        };
        let channel_mask = speakers(&node);
        let format = Format {
            sample_rate: options.preferred_rate.filter(|&r| r > 0).unwrap_or(DEFAULT_RATE),
            channels: channel_mask.count_ones() as u16,
            sample_format: SampleFormat::F32,
        };
        let packet_frames = if options.low_latency { LOW_LATENCY_FRAMES } else { PACKET_FRAMES };
        tracing::debug!(
            "audio capture: {}, delivering {} Hz, {} ch, fill silence {}",
            match kind {
                Kind::DefaultOutput => "the default output device",
                Kind::Output(_) => "a chosen output device",
                Kind::Input(_) => "an input device",
                Kind::OwnDevice => "BlueCaster's own output device",
                Kind::App { .. } => "an app",
            },
            format.sample_rate,
            format.channels,
            options.fill_silence
        );
        Ok(Opened {
            format,
            channel_mask,
            kind,
            packet_frames: packet_frames.max(node.least_quantum),
            options: options.clone(),
        })
    }

    /// Start the stream on a thread of its own, delivering to `sink`
    pub fn start(self, sink: Box<dyn Sink>) -> Result<(JoinHandle<()>, Arc<Shared>), CaptureError> {
        let shared = Arc::new(Shared::default());
        let thread_shared = shared.clone();
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("audio-capture".into())
            .spawn(move || self.run(sink, &ready_tx, &thread_shared))
            .map_err(|e| CaptureError::Thread(e.to_string()))?;
        match ready_rx.recv_timeout(START_TIMEOUT) {
            Ok(Ok(())) => Ok((thread, shared)),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                // Its loop sees this and ends the thread
                shared.stop.store(true, Ordering::Release);
                tracing::warn!("audio capture: starting timed out");
                Err(CaptureError::Timeout("starting the audio stream"))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let _ = thread.join();
                Err(CaptureError::ThreadGone)
            }
        }
    }

    /// Close without starting: nothing is open yet
    pub fn close(self) {}

    /// Body of the capture thread
    fn run(self, sink: Box<dyn Sink>, ready: &mpsc::SyncSender<Result<(), CaptureError>>, shared: &Arc<Shared>) {
        let _panic_guard = crate::PanicGuard(shared.clone());
        let frames = u64::from(self.packet_frames) * u64::from(self.format.sample_rate) / u64::from(LATENCY_RATE);
        let shape =
            StreamShape { device_rate: self.format.sample_rate, format: self.format, packet_frames: frames as usize };
        let period = shape.period();
        shared.period_us.store(period.as_micros() as u64, Ordering::Relaxed);
        let link = Arc::new(Link {
            packets: Mutex::new(Some(Packets::new(shape, &self.options, sink, shared.clone()))),
            started: Instant::now(),
            last_packet_us: AtomicU64::new(0),
            end: OnceLock::new(),
        });
        let result = self.stream(&link, shared, ready, period);
        // No callback runs any more: the sink ends here
        link.packets.lock().ok().and_then(|mut p| p.take());
        if let Err(e) = result {
            tracing::warn!("audio capture: {e}");
            // Already ready: the end it is, for the owner to see
            if let Err(mpsc::TrySendError::Full(_) | mpsc::TrySendError::Disconnected(_)) = ready.try_send(Err(e)) {
                shared.end(EndReason::Error(0));
            }
            return;
        }
        tracing::debug!(
            "audio capture: totals: {} frames, {} silence frames ({} filled), {} discontinuities ({} frames lost)",
            shared.frames.load(Ordering::Relaxed),
            shared.silence_frames.load(Ordering::Relaxed),
            shared.filled_frames.load(Ordering::Relaxed),
            shared.discontinuities.load(Ordering::Relaxed),
            shared.lost_frames.load(Ordering::Relaxed)
        );
        match link.end.get() {
            Some(reason) => {
                tracing::info!("audio capture ended: {reason:?}");
                shared.end(*reason);
            }
            None => tracing::info!("audio capture stopped"),
        }
    }

    /// Makes the stream and runs PipeWire's loop until the capture is
    /// stopped or ends by itself (`link.end`)
    fn stream(
        &self,
        link: &Arc<Link>,
        shared: &Arc<Shared>,
        ready: &mpsc::SyncSender<Result<(), CaptureError>>,
        period: Duration,
    ) -> Result<(), CaptureError> {
        pipewire::init();
        let quiet_after = silence_threshold(period);
        let main_loop = MainLoopRc::new(None).map_err(|e| error("starting PipeWire", &e))?;
        let context = context(&main_loop).map_err(|e| error("starting PipeWire", &e))?;
        let core = context.connect_rc(None).map_err(|_| CaptureError::NoAudioServer)?;
        let core_link = link.clone();
        let _core_listener = core
            .add_listener_local()
            .error(move |id, _, code, _| {
                if id == CORE_ID && code == CONNECTION_LOST {
                    core_link.end(EndReason::ServiceStopped);
                }
            })
            .register();

        let stream = StreamBox::new(&core, "BlueCaster", self.properties()).map_err(|e| error("the stream", &e))?;
        // Two listeners: the packets come on another thread than the states,
        // and a listener's callbacks share their data
        let (data_link, data_shared) = (link.clone(), shared.clone());
        let is_app = matches!(self.kind, Kind::App { .. });
        let channels = self.stream_mask().count_ones() as usize;
        let mut samples: Vec<f32> = Vec::with_capacity(MAX_PACKET_FRAMES * channels);
        let data_listener = stream
            .add_local_listener::<()>()
            .process(
                move |stream, ()| {
                    while deliver(stream, channels, is_app, &mut samples, &data_link, &data_shared) {}
                },
            )
            .register()
            .map_err(|e| error("the stream", &e))?;
        // Why the stream failed before it was ready
        let failure: Rc<Cell<Option<String>>> = Rc::default();
        let (state_link, state_failure, state_ready) = (link.clone(), failure.clone(), ready.clone());
        let format = self.format;
        let is_ready = Cell::new(false);
        // The stream's node, once PipeWire has it
        let node: Rc<Cell<Option<u32>>> = Rc::default();
        let state_node = node.clone();
        let state_listener = stream
            .add_local_listener::<()>()
            .state_changed(move |stream, (), _, state| match state {
                StreamState::Paused | StreamState::Streaming => {
                    state_node.set(Some(stream.node_id()));
                    if !is_ready.replace(true) {
                        let _ = state_ready.try_send(Ok(()));
                        tracing::info!(
                            "audio capture started: {} Hz, {} ch, {:?}, period {:.2} ms",
                            format.sample_rate,
                            format.channels,
                            format.sample_format,
                            period.as_secs_f64() * 1000.0
                        );
                    }
                }
                StreamState::Error(message) => {
                    if !is_ready.get() {
                        state_failure.set(Some(message));
                    }
                    state_link.end(EndReason::DeviceInvalidated);
                }
                StreamState::Unconnected => state_link.end(EndReason::DeviceInvalidated),
                StreamState::Connecting => {}
            })
            .register()
            .map_err(|e| error("the stream", &e))?;

        let format = self.format_param()?;
        let param = Pod::from_bytes(&format).ok_or_else(|| self.unsupported())?;
        let mut flags = StreamFlags::MAP_BUFFERS | StreamFlags::RT_PROCESS;
        if self.kind != Kind::OwnDevice && !is_app {
            flags |= StreamFlags::AUTOCONNECT;
        }
        stream.connect(Direction::Input, None, flags, &mut [param]).map_err(|e| error("the stream", &e))?;

        let app = match &self.kind {
            Kind::App { process, key } => {
                let links = Links::new(&core, key.clone()).map_err(|e| error("the app's streams", &e))?;
                Some((*process, RefCell::new(links)))
            }
            _ => None,
        };
        let ticks = Cell::new(0u32);
        let (tick_link, tick_shared, weak_loop) = (link.clone(), shared.clone(), main_loop.downgrade());
        let timer = main_loop.loop_().add_timer(move |_| {
            if tick_shared.stop.load(Ordering::Acquire) || tick_link.end.get().is_some() {
                if let Some(l) = weak_loop.upgrade() {
                    l.quit();
                }
                return;
            }
            tick_link.fill(quiet_after);
            let Some((process, links)) = &app else { return };
            let tick = ticks.replace(ticks.get().wrapping_add(1));
            if tick.is_multiple_of(LINK_TICKS)
                && let Some(own) = node.get()
            {
                links.borrow_mut().update(own);
            }
            if tick.is_multiple_of(EXIT_TICKS) && apps::process_exited(*process) {
                tick_link.end(EndReason::ProcessExited);
            }
        });
        timer
            .update_timer(Some(WAKE), Some(WAKE))
            .into_result()
            .map_err(|e| CaptureError::Wasapi { context: "the capture's timer", message: e.to_string() })?;
        // Only now: setting PipeWire up takes longer than a real-time thread
        // should. PipeWire's own thread may wait for this one (`Link`).
        let priority = crate::register_mmcss();
        main_loop.run();
        drop(priority);

        // The disconnect waits for the real-time thread to let go of the
        // stream; only then may the listeners go. It must not count as the
        // stream's end when the capture was stopped.
        drop(timer);
        drop(state_listener);
        let _ = stream.disconnect();
        drop(data_listener);
        match failure.take() {
            Some(message) => Err(CaptureError::Wasapi { context: "starting the stream", message }),
            None => Ok(()),
        }
    }

    fn properties(&self) -> PropertiesBox {
        let mut p = PropertiesBox::new();
        p.insert("application.name", OWN_DEVICE_NAME);
        p.insert("node.latency", format!("{}/{LATENCY_RATE}", self.packet_frames));
        // The pipeline mixes the channels, so nothing is added here
        p.insert("channelmix.upmix", "false");
        if self.kind == Kind::OwnDevice {
            p.insert("media.class", "Audio/Sink");
            p.insert("node.name", OWN_DEVICE);
            p.insert("node.description", OWN_DEVICE_NAME);
            p.insert("node.virtual", "true");
            return p;
        }
        p.insert("media.type", "Audio");
        p.insert("media.category", "Capture");
        p.insert("media.role", "Music");
        p.insert("node.name", "bluecaster-capture");
        p.insert("node.description", "BlueCaster capture");
        // Neither a device nor a volume remembered from another time
        p.insert("state.restore-target", "false");
        p.insert("state.restore-props", "false");
        if !matches!(self.kind, Kind::Input(_) | Kind::App { .. }) {
            p.insert("stream.capture.sink", "true");
        }
        if let Kind::Output(name) | Kind::Input(name) = &self.kind {
            p.insert("target.object", name.as_str());
            // End when the device goes away instead of recording another one
            p.insert("node.dont-reconnect", "true");
            p.insert("node.dont-fallback", "true");
        }
        p
    }

    /// The speakers of PipeWire's stream. An app's surround is mixed down
    /// here: the format is told before the app plays.
    fn stream_mask(&self) -> u32 {
        if matches!(self.kind, Kind::App { .. }) { links::MASK } else { self.channel_mask }
    }

    /// The one format the stream offers, as PipeWire reads it
    fn format_param(&self) -> Result<Vec<u8>, CaptureError> {
        let mut info = AudioInfoRaw::new();
        info.set_format(AudioFormat::F32LE);
        info.set_rate(self.format.sample_rate);
        let mask = self.stream_mask();
        info.set_channels(mask.count_ones());
        let mut position = info.position();
        for (slot, (_, channel)) in position.iter_mut().zip(SPEAKERS.iter().filter(|(bit, _)| mask & bit != 0)) {
            *slot = *channel;
        }
        info.set_position(position);
        let object = Value::Object(Object {
            type_: SpaTypes::ObjectParamFormat.as_raw(),
            id: ParamType::EnumFormat.as_raw(),
            properties: info.into(),
        });
        let (cursor, _) = PodSerializer::serialize(Cursor::new(Vec::new()), &object).map_err(|_| self.unsupported())?;
        Ok(cursor.into_inner())
    }

    fn unsupported(&self) -> CaptureError {
        CaptureError::UnsupportedFormat(format!("{} Hz, {} channels", self.format.sample_rate, self.format.channels))
    }
}

/// The speakers to record of a device: its own, or stereo where they are not
/// known. PipeWire mixes a mono device, too.
fn speakers(node: &CaptureNode) -> u32 {
    if node.channels > 2 && node.mask != 0 { node.mask } else { STEREO_MASK }
}

/// Between PipeWire's real-time thread and the capture thread
struct Link {
    /// None after the stream ended.
    ///
    /// The real-time thread takes this lock for every packet. The capture
    /// thread takes it only once no packet has come for a while, for one call
    /// of the sink, which does not block. So the real-time thread waits at
    /// most when a packet ends a quiet stretch, and then only for that call.
    packets: Mutex<Option<Packets>>,
    /// Time zero of the packets
    started: Instant,
    /// When the last packet came (µs since `started`)
    last_packet_us: AtomicU64,
    /// Why the stream ended by itself: the first reason stays
    end: OnceLock<EndReason>,
}

impl Link {
    fn end(&self, reason: EndReason) {
        let _ = self.end.set(reason);
    }

    /// A packet, on PipeWire's real-time thread. `at`: PipeWire's time of its
    /// first frame.
    fn packet(&self, samples: &[f32], at: Duration, shared: &Shared) {
        if self.end.get().is_some() || shared.stop.load(Ordering::Acquire) {
            return;
        }
        let now = self.started.elapsed();
        self.last_packet_us.store(now.as_micros() as u64, Ordering::Relaxed);
        let Ok(mut packets) = self.packets.lock() else { return };
        let Some(packets) = packets.as_mut() else { return };
        // A panic must not unwind into PipeWire
        if catch_unwind(AssertUnwindSafe(|| packets.packet(samples, at, now, false))).is_err() {
            self.end(EndReason::Panicked);
        }
    }

    /// Fills the silence that is due once no packet has come for
    /// `quiet_after`: a device nobody plays to sends none
    fn fill(&self, quiet_after: Duration) {
        let last = Duration::from_micros(self.last_packet_us.load(Ordering::Relaxed));
        if self.started.elapsed().saturating_sub(last) < quiet_after {
            return;
        }
        if let Ok(mut packets) = self.packets.lock()
            && let Some(packets) = packets.as_mut()
        {
            // Read under the lock: a packet may have come in between
            let now = self.started.elapsed();
            if catch_unwind(AssertUnwindSafe(|| packets.fill(now))).is_err() {
                self.end(EndReason::Panicked);
            }
        }
    }
}

/// Hands the stream's next buffer on; false if there is none. `app`: mixed
/// down to stereo.
fn deliver(stream: &Stream, channels: usize, app: bool, samples: &mut Vec<f32>, link: &Link, shared: &Shared) -> bool {
    let Some(mut buffer) = stream.dequeue_buffer() else { return false };
    let at = stream.time().map_or(Duration::ZERO, |t| {
        let rate = t.rate();
        let nanos = u128::from(t.ticks()) * 1_000_000_000 * u128::from(rate.num) / u128::from(rate.denom.max(1));
        Duration::from_nanos(u64::try_from(nanos).unwrap_or(0))
    });
    let Some(data) = buffer.datas_mut().first_mut() else { return true };
    let (offset, size) = (data.chunk().offset() as usize, data.chunk().size() as usize);
    let Some(bytes) = data.data().and_then(|b| b.get(offset..offset.checked_add(size)?)) else { return true };
    let whole = bytes.len() - bytes.len() % (channels * size_of::<f32>());
    samples.clear();
    samples.extend(bytes[..whole].as_chunks::<4>().0.iter().map(|&b| f32::from_le_bytes(b)));
    if app {
        links::downmix(samples);
    }
    link.packet(samples, at, shared);
    true
}

/// PipeWire's context, set up so that its thread for the audio is a real-time
/// one. PipeWire has a configuration of its own for such clients: with the
/// usual one, version 1.0 leaves that thread a normal one. A PipeWire without
/// the file gets the usual one.
fn context(main_loop: &MainLoopRc) -> Result<ContextRc, pipewire::Error> {
    let mut real_time = PropertiesBox::new();
    real_time.insert("config.name", "client-rt.conf");
    ContextRc::new(main_loop, Some(real_time)).or_else(|_| ContextRc::new(main_loop, None))
}

fn error(context: &'static str, e: &pipewire::Error) -> CaptureError {
    CaptureError::Wasapi { context, message: e.to_string() }
}

// What needs a running PipeWire is in tests/pipewire.rs
#[cfg(test)]
mod tests {
    use super::*;

    fn opened(kind: Kind, mask: u32) -> Opened {
        let format =
            Format { sample_rate: 44_100, channels: mask.count_ones() as u16, sample_format: SampleFormat::F32 };
        Opened { format, channel_mask: mask, kind, packet_frames: PACKET_FRAMES, options: CaptureOptions::default() }
    }

    #[test]
    fn unknown_speakers_become_stereo() {
        let node = |channels, mask| CaptureNode { channels, mask, least_quantum: 0 };
        assert_eq!(speakers(&node(2, 0x3)), 0x3);
        assert_eq!(speakers(&node(1, 0x4)), 0x3);
        assert_eq!(speakers(&node(6, 0x3f)), 0x3f);
        // A sound card's raw channels
        assert_eq!(speakers(&node(8, 0)), 0x3);
    }

    #[test]
    fn only_a_chosen_device_is_named() {
        let get = |kind, key: &str| opened(kind, 0x3).properties().get(key).map(str::to_owned);
        assert_eq!(get(Kind::DefaultOutput, "target.object"), None);
        assert_eq!(get(Kind::DefaultOutput, "stream.capture.sink").as_deref(), Some("true"));
        assert_eq!(get(Kind::Output("x".into()), "target.object").as_deref(), Some("x"));
        assert_eq!(get(Kind::Input("x".into()), "stream.capture.sink"), None);
        assert_eq!(get(Kind::OwnDevice, "media.class").as_deref(), Some("Audio/Sink"));
        let app = Kind::App { process: 1, key: "x".into() };
        assert_eq!((get(app.clone(), "target.object"), get(app, "stream.capture.sink")), (None, None));
        assert_eq!(get(Kind::OwnDevice, "node.latency").as_deref(), Some("512/48000"));
    }

    #[test]
    fn the_format_names_the_speakers_in_the_masks_order() {
        let bytes = opened(Kind::DefaultOutput, 0x3f).format_param().unwrap();
        let mut info = AudioInfoRaw::new();
        info.parse(Pod::from_bytes(&bytes).unwrap()).unwrap();
        assert_eq!((info.rate(), info.channels(), info.format()), (44_100, 6, AudioFormat::F32LE));
        let expected: Vec<u32> = SPEAKERS[..6].iter().map(|&(_, c)| c).collect();
        assert_eq!(info.position()[..6], expected[..]);
    }
}
