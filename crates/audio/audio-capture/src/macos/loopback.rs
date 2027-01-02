//! Core Audio capture through the `cpal` crate: what an output device plays
//! (the default one or a chosen one), what one app plays, or an input device
//! as it is.
//!
//! [`Opened::open`] finds the device and settles the format. Nothing is
//! opened until [`Opened::start`], whose thread builds the stream, owns it
//! and drops it at the end. Core Audio calls back with each packet on a
//! real-time thread of its own, and the sink is called from there. The
//! capture thread only fills silence and watches for the end.
//!
//! What an output device plays comes from a process tap that cpal creates:
//! - It takes macOS 14.6 or later. An earlier version gets
//!   [`CaptureError::Unsupported`].
//! - It takes the user's permission to record system audio, and the app's
//!   Info.plist must say what for. cpal has no way to ask whether it was
//!   given. Where Core Audio reports the refusal, `start` fails; where it
//!   delivers zeros instead, the capture is silent. The microphone is the
//!   same.
//! - cpal taps only a device without an input. It records any other one
//!   through that input. For a headset that is the microphone, not what
//!   plays, so hardware with both sides gets a tap of our own
//!   ([`mac_sys::audio_tap`]). cpal then records the device made around it.
//!
//! An app has a tap of our own too, of all its processes ([`crate::app`]). The
//! tap follows the app's processes as they come and go, and the capture ends
//! when the app does ([`EndReason::ProcessExited`]). The two kinds of taps of
//! our own have not run on a Mac yet.
//!
//! A loopback driver (a virtual device with both sides) needs no tap: what is
//! played to it comes out of its input, which is recorded in its place. Core
//! Audio tells such a driver by its transport type ([`crate::side`]). As
//! with every input, it takes the permission for the microphone.
//!
//! What differs from the WASAPI backend:
//! - The device keeps its rate. A stream at another rate would make cpal
//!   switch the device itself, for every app. A preferred rate is converted
//!   to here ([`crate::packets`]).
//! - The samples are always 32-bit float.
//! - Only stereo has a channel mask. cpal does not tell the speakers of more
//!   channels.
//! - Nothing marks a packet as silent. With the silence fill, a packet of
//!   zeros counts as silence.
//! - Gaps come from the time stamps of the packets and from Core Audio's
//!   overload reports.
//! - `raw` changes nothing: cpal's input has no voice processing.
//!   `low_latency` changes nothing either: the packets keep the device's
//!   buffer size.
//!
//! The capture stays with the device it opened when the default changes, as
//! on Windows. It ends with [`EndReason::DeviceInvalidated`] when the device
//! goes away or changes its rate.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, Device, ErrorKind, InputCallbackInfo, Stream, StreamConfig};
use mac_sys::audio::{self, Transport};
use mac_sys::audio_notify::ProcessWatch;
use mac_sys::audio_process::AudioProcess;
use mac_sys::audio_tap::Tap;
use mac_sys::system;

use crate::format::{DEFAULT_RATE, STEREO_MASK};
use crate::packets::{Packets, StreamShape};
use crate::side::{Playing, Side};
use crate::silence::silence_threshold;
use crate::target::Target;
use crate::{CaptureError, CaptureOptions, EndReason, Format, SampleFormat, Shared, Sink, app, apps};

/// How long `start` waits for Core Audio
const START_TIMEOUT: Duration = Duration::from_secs(5);
/// How often the capture thread looks for the end and fills silence
const WAKE: Duration = Duration::from_millis(10);
/// Frames of a packet where the device does not tell: Core Audio's default
const DEFAULT_PACKET_FRAMES: usize = 512;
/// How often the capture thread looks whether the app still runs, in turns
/// of [`WAKE`]
const EXIT_TURNS: u32 = 25;
/// How long a tap's device may take to appear with its format
const TAP_TIMEOUT: Duration = Duration::from_secs(1);

/// What is captured
enum What {
    Device(Device, Side),
    /// All processes of the app that `process_id` belongs to
    App {
        name: String,
        process_id: u32,
    },
}

/// What a running capture has open. The stream goes first: it records the
/// tap's device.
struct Open {
    _stream: Stream,
    tap: Option<Tap>,
    app: Option<AppTap>,
}

/// What the stream is built from
struct Recorded {
    device: Device,
    rate: u32,
    channels: u16,
    tap: Option<Tap>,
    app: Option<AppTap>,
}

/// What an app's tap follows
struct AppTap {
    name: String,
    process_id: u32,
    recorded: Vec<AudioProcess>,
    /// The processes that use audio are others now
    changed: Arc<AtomicBool>,
    _watch: ProcessWatch,
}

/// A device or an app that is ready to be captured
pub(crate) struct Opened {
    pub format: Format,
    /// The speakers of the interleaved channels (as on Windows:
    /// WAVEFORMATEXTENSIBLE dwChannelMask; 0 = not stated)
    pub channel_mask: u32,
    what: What,
    options: CaptureOptions,
}

impl Opened {
    pub fn open(target: Target, options: &CaptureOptions) -> Result<Opened, CaptureError> {
        let host = cpal::default_host();
        let what = match target {
            Target::Device(id) => {
                let device = match id {
                    // Without a default device cpal can return one that does not exist
                    None => host.default_output_device().filter(|d| d.id().is_ok()).ok_or(CaptureError::NoDevice)?,
                    Some(id) => find(host.output_devices().map_err(|e| error("listing the output devices", &e))?, id)?,
                };
                let playing = Playing { has_input: device.supports_input(), is_virtual: is_virtual(&device) };
                let side = playing.side(system::version()).map_err(CaptureError::Unsupported)?;
                What::Device(device, side)
            }
            Target::Input(id) => What::Device(
                find(host.input_devices().map_err(|e| error("listing the input devices", &e))?, id)?,
                Side::Input,
            ),
            Target::Process(process_id) => {
                if !apps::app_capture_supported() {
                    return Err(CaptureError::Unsupported("capturing an app before macOS 14.6"));
                }
                let name = apps::app_of_process(process_id).ok_or(CaptureError::ProcessNotFound(process_id))?;
                What::App { name, process_id }
            }
        };
        let (device_rate, channels) = match &what {
            What::Device(device, side) => device_format(device, *side)?,
            // The tap mixes to stereo. Its rate is known once it is there.
            What::App { .. } => (DEFAULT_RATE, 2),
        };
        let format = Format {
            sample_rate: options.preferred_rate.filter(|&r| r > 0).unwrap_or(device_rate),
            channels,
            sample_format: SampleFormat::F32,
        };
        tracing::debug!(
            "audio capture: {} at {device_rate} Hz, {channels} ch, delivering {} Hz, fill silence {}",
            match &what {
                What::Device(_, Side::Output) => "an output device",
                What::Device(_, Side::OwnTap) => "an output device that also records",
                What::Device(_, Side::Input) => "an input",
                What::App { .. } => "an app",
            },
            format.sample_rate,
            options.fill_silence
        );
        let channel_mask = if channels == 2 { STEREO_MASK } else { 0 };
        Ok(Opened { format, channel_mask, what, options: options.clone() })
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
                // The thread is stuck inside Core Audio and cannot be
                // interrupted. It ends by itself once the call returns.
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
        let link = Arc::new(Link::new());
        let (mut open, period) = match self.play(sink, &link, shared) {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!("audio capture: {e}");
                let _ = ready.send(Err(e));
                return;
            }
        };
        if ready.send(Ok(())).is_err() {
            return; // `start` gave up waiting
        }
        tracing::info!(
            "audio capture started: {} Hz, {} ch, {:?}, period {:.2} ms",
            self.format.sample_rate,
            self.format.channels,
            self.format.sample_format,
            period.as_secs_f64() * 1000.0
        );
        let reason = watch(&link, shared, period, |turn| open.follow(turn));
        // No callback runs once the stream is gone. The sink goes after it,
        // so a callback that is still on its way finds none.
        drop(open);
        link.packets.lock().ok().and_then(|mut p| p.take());
        tracing::debug!(
            "audio capture: totals: {} frames, {} silence frames ({} filled), {} discontinuities ({} frames lost)",
            shared.frames.load(Ordering::Relaxed),
            shared.silence_frames.load(Ordering::Relaxed),
            shared.filled_frames.load(Ordering::Relaxed),
            shared.discontinuities.load(Ordering::Relaxed),
            shared.lost_frames.load(Ordering::Relaxed)
        );
        match reason {
            Some(reason) => {
                tracing::info!("audio capture ended: {reason:?}");
                shared.end(reason);
            }
            None => tracing::info!("audio capture stopped"),
        }
    }

    /// The device to record, with a tap where that takes one of our own
    fn recorded(&self) -> Result<Recorded, CaptureError> {
        let (tap, app) = match &self.what {
            // Read again: cpal switches the device to the rate it is given,
            // and the user may have changed it since `open`
            What::Device(device, side @ (Side::Output | Side::Input)) => {
                let (rate, channels) = device_format(device, *side)?;
                return Ok(Recorded { device: device.clone(), rate, channels, tap: None, app: None });
            }
            What::Device(device, Side::OwnTap) => {
                let id = device.id().map_err(|e| error("reading the device's ID", &e))?;
                (Tap::of_device(id.id()), None)
            }
            What::App { name, process_id } => {
                let app = AppTap::new(name.clone(), *process_id)?;
                (Tap::of_processes(&app.recorded), Some(app))
            }
        };
        let tap = tap.map_err(|e| tap_error(&e))?;
        let (device, (rate, channels)) = tap_device(&tap)?;
        Ok(Recorded { device, rate, channels, tap: Some(tap), app })
    }

    /// Builds the stream and plays it: what is open and the stream's period
    fn play(
        &self,
        sink: Box<dyn Sink>,
        link: &Arc<Link>,
        shared: &Arc<Shared>,
    ) -> Result<(Open, Duration), CaptureError> {
        let Recorded { device, rate: device_rate, channels, tap, app } = self.recorded()?;
        if channels != self.format.channels {
            let message = "the device changed its channels".to_owned();
            return Err(CaptureError::Wasapi { context: "starting the stream", message });
        }
        let config = StreamConfig { channels, sample_rate: device_rate, buffer_size: BufferSize::Default };
        let (data_link, data_shared, error_link) = (link.clone(), shared.clone(), link.clone());
        let stream = device
            .build_input_stream(
                config,
                move |samples: &[f32], info: &InputCallbackInfo| data_link.packet(samples, info, &data_shared),
                move |e: cpal::Error| error_link.error(e.kind()),
                None,
            )
            .map_err(|e| error("building the stream", &e))?;
        let packet_frames = stream.buffer_size().ok().filter(|&n| n > 0).map_or(DEFAULT_PACKET_FRAMES, |n| n as usize);
        let shape = StreamShape { device_rate, format: self.format, packet_frames };
        let period = shape.period();
        shared.period_us.store(period.as_micros() as u64, Ordering::Relaxed);
        let packets = Packets::new(shape, &self.options, sink, shared.clone());
        if let Ok(mut slot) = link.packets.lock() {
            *slot = Some(packets);
        }
        // Time zero of the packets
        let _ = link.started.set(Instant::now());
        stream.play().map_err(|e| error("starting the stream", &e))?;
        Ok((Open { _stream: stream, tap, app }, period))
    }
}

impl Open {
    /// Keeps up with the app, on the capture thread in each turn: why the
    /// capture has ended, if it has
    fn follow(&mut self, turn: u32) -> Option<EndReason> {
        let (Some(app), Some(tap)) = (&mut self.app, &mut self.tap) else { return None };
        if turn.is_multiple_of(EXIT_TURNS) && apps::process_exited(app.process_id) {
            return Some(EndReason::ProcessExited);
        }
        if !app.changed.swap(false, Ordering::Relaxed) {
            return None;
        }
        let processes = app::changed(&app.recorded, apps::processes_of(&app.name))?;
        // Opened again by whoever asked for the app, with a new tap
        if let Err(e) = tap.set_processes(&processes) {
            tracing::warn!("audio capture: following the app's processes: {e}");
            return Some(EndReason::Error(0));
        }
        tracing::debug!("audio capture: the app has {} processes that use audio", processes.len());
        app.recorded = processes;
        None
    }
}

impl AppTap {
    fn new(name: String, process_id: u32) -> Result<AppTap, CaptureError> {
        let changed = Arc::new(AtomicBool::new(false));
        let told = changed.clone();
        // Before the list is read, so that no change is missed
        let watch = ProcessWatch::new(move || told.store(true, Ordering::Relaxed)).map_err(|e| tap_error(&e))?;
        let recorded = apps::processes_of(&name);
        if recorded.is_empty() {
            return Err(CaptureError::ProcessNotFound(process_id));
        }
        Ok(AppTap { name, process_id, recorded, changed, _watch: watch })
    }
}

/// The device made around `tap`, and its format. Core Audio may take a moment
/// to list a new device.
fn tap_device(tap: &Tap) -> Result<(Device, (u32, u16)), CaptureError> {
    let end = Instant::now() + TAP_TIMEOUT;
    loop {
        let found = cpal::default_host()
            .devices()
            .map_err(|e| error("listing the audio devices", &e))
            .and_then(|devices| find(devices, tap.device_uid().to_owned()))
            .and_then(|device| device_format(&device, Side::Input).map(|format| (device, format)))
            // Without its input, cpal would take it for an output device
            .and_then(|found| if found.0.supports_input() { Ok(found) } else { Err(CaptureError::NoDevice) });
        match found {
            Err(_) if Instant::now() < end => thread::sleep(WAKE),
            found => return found,
        }
    }
}

/// Between Core Audio's callbacks and the capture thread
struct Link {
    /// None before the stream plays and after it ended.
    ///
    /// The callback takes this lock for every packet. The capture thread
    /// takes it only once no packet has come for a while, for one call of
    /// the sink, which does not block. So a callback waits at most when it
    /// ends a quiet stretch, and then only for that call.
    packets: Mutex<Option<Packets>>,
    started: OnceLock<Instant>,
    /// When the last packet came (µs since `started`)
    last_packet_us: AtomicU64,
    /// Core Audio reported lost audio since the last packet
    overload: AtomicBool,
    /// Why the stream ended by itself: the first reason stays
    end: OnceLock<EndReason>,
}

impl Link {
    fn new() -> Link {
        Link {
            packets: Mutex::new(None),
            started: OnceLock::new(),
            last_packet_us: AtomicU64::new(0),
            overload: AtomicBool::new(false),
            end: OnceLock::new(),
        }
    }

    fn now(&self) -> Duration {
        self.started.get().map_or(Duration::ZERO, Instant::elapsed)
    }

    /// The data callback, on Core Audio's real-time thread
    fn packet(&self, samples: &[f32], info: &InputCallbackInfo, shared: &Shared) {
        if self.end.get().is_some() || shared.stop.load(Ordering::Acquire) {
            return;
        }
        let now = self.now();
        self.last_packet_us.store(now.as_micros() as u64, Ordering::Relaxed);
        let Ok(mut packets) = self.packets.lock() else { return };
        let Some(packets) = packets.as_mut() else { return };
        let at = Duration::from_nanos(info.timestamp().callback.as_nanos() as u64);
        let overload = self.overload.swap(false, Ordering::Relaxed);
        // A panic must not unwind into Core Audio
        if catch_unwind(AssertUnwindSafe(|| packets.packet(samples, at, now, overload))).is_err() {
            let _ = self.end.set(EndReason::Panicked);
        }
    }

    /// The error callback. An overload comes on a real-time thread.
    fn error(&self, kind: ErrorKind) {
        if kind == ErrorKind::Xrun {
            self.overload.store(true, Ordering::Relaxed);
        } else if let Some(reason) = end_reason(kind) {
            let _ = self.end.set(reason);
        }
    }
}

/// Fills silence until the stream ends: why it did, or None when it was
/// stopped
///
/// `follow` runs in each turn, with the turn's number, and may end it too.
fn watch(
    link: &Link,
    shared: &Shared,
    period: Duration,
    mut follow: impl FnMut(u32) -> Option<EndReason>,
) -> Option<EndReason> {
    let quiet_after = silence_threshold(period);
    let mut turn: u32 = 0;
    loop {
        if shared.stop.load(Ordering::Acquire) {
            return None;
        }
        if let Some(reason) = link.end.get() {
            return Some(*reason);
        }
        if let Some(reason) = follow(turn) {
            return Some(reason);
        }
        turn = turn.wrapping_add(1);
        thread::sleep(WAKE);
        let last = Duration::from_micros(link.last_packet_us.load(Ordering::Relaxed));
        if link.now().saturating_sub(last) < quiet_after {
            continue;
        }
        if let Ok(mut packets) = link.packets.lock()
            && let Some(packets) = packets.as_mut()
        {
            // Read under the lock: a packet may have come in between
            packets.fill(link.now());
        }
    }
}

/// Why a stream that reports `kind` has ended; None if it goes on
fn end_reason(kind: ErrorKind) -> Option<EndReason> {
    match kind {
        ErrorKind::Xrun | ErrorKind::DeviceChanged | ErrorKind::RealtimeDenied => None,
        // The device is gone, or runs at another rate
        ErrorKind::DeviceNotAvailable | ErrorKind::StreamInvalidated => Some(EndReason::DeviceInvalidated),
        ErrorKind::HostUnavailable => Some(EndReason::ServiceStopped),
        _ => Some(EndReason::Error(0)),
    }
}

/// The device whose UID is `id`
fn find(mut devices: impl Iterator<Item = Device>, id: String) -> Result<Device, CaptureError> {
    devices.find(|d| d.id().is_ok_and(|known| known.id() == id)).ok_or(CaptureError::DeviceNotFound(id))
}

/// Whether Core Audio says the device is a driver without hardware. False if
/// it does not tell: the device's input could be a microphone.
fn is_virtual(device: &Device) -> bool {
    let known = device.id().ok().and_then(|id| audio::Device::from_uid(id.id()).ok().flatten());
    known.is_some_and(|d| d.transport() == Ok(Transport::Virtual))
}

/// The rate and channels the device runs at
fn device_format(device: &Device, side: Side) -> Result<(u32, u16), CaptureError> {
    let config = match side {
        Side::Output | Side::OwnTap => device.default_output_config(),
        Side::Input => device.default_input_config(),
    }
    .map_err(|e| error("reading the device's format", &e))?;
    let (rate, channels) = (config.sample_rate(), config.channels());
    if rate == 0 || channels == 0 {
        return Err(CaptureError::UnsupportedFormat(format!("{rate} Hz, {channels} channels")));
    }
    Ok((rate, channels))
}

fn tap_error(e: &mac_sys::Error) -> CaptureError {
    CaptureError::Wasapi { context: "making a tap", message: e.to_string() }
}

fn error(context: &'static str, e: &cpal::Error) -> CaptureError {
    match e.kind() {
        ErrorKind::UnsupportedConfig => CaptureError::UnsupportedFormat(e.to_string()),
        ErrorKind::PermissionDenied => CaptureError::Wasapi { context, message: format!("permission denied ({e})") },
        _ => CaptureError::Wasapi { context, message: e.to_string() },
    }
}

// These run without a permission to record and maybe without a device, so
// none of them starts a stream
#[cfg(test)]
mod tests {
    use cpal::{InputStreamTimestamp, StreamInstant};

    use super::*;

    /// Opening reads the format only. A machine without a loopback driver
    /// passes.
    #[test]
    fn a_loopback_driver_opens_on_its_input() {
        for d in crate::render_devices().unwrap().into_iter().filter(|d| d.capture_name.is_some()) {
            match Opened::open(Target::Device(Some(d.id)), &CaptureOptions::default()) {
                Ok(opened) => assert!(matches!(opened.what, What::Device(_, Side::Input))),
                Err(e) => assert!(!matches!(e, CaptureError::Unsupported(_)), "refused"),
            }
        }
    }

    #[test]
    fn only_a_lost_device_or_a_failure_ends_the_stream() {
        assert_eq!(end_reason(ErrorKind::Xrun), None);
        assert_eq!(end_reason(ErrorKind::DeviceChanged), None);
        assert_eq!(end_reason(ErrorKind::DeviceNotAvailable), Some(EndReason::DeviceInvalidated));
        assert_eq!(end_reason(ErrorKind::StreamInvalidated), Some(EndReason::DeviceInvalidated));
        assert_eq!(end_reason(ErrorKind::BackendError), Some(EndReason::Error(0)));
    }

    #[test]
    fn the_first_reason_stays() {
        let link = Link::new();
        link.error(ErrorKind::Xrun);
        assert!(link.overload.load(Ordering::Relaxed) && link.end.get().is_none());
        link.error(ErrorKind::DeviceNotAvailable);
        link.error(ErrorKind::BackendError);
        assert_eq!(watch(&link, &Shared::default(), WAKE, |_| None), Some(EndReason::DeviceInvalidated));
    }

    /// As when the app exits: seen by the turns, not by the stream
    #[test]
    fn what_is_followed_can_end_the_stream() {
        let mut turns = Vec::new();
        let ended = watch(&Link::new(), &Shared::default(), Duration::from_secs(1), |turn| {
            turns.push(turn);
            (turn == 2).then_some(EndReason::ProcessExited)
        });
        assert_eq!((ended, turns), (Some(EndReason::ProcessExited), vec![0, 1, 2]));
    }

    #[test]
    fn a_panicking_sink_ends_the_stream() {
        struct Broken;
        impl Sink for Broken {
            fn audio(&mut self, _data: &[u8], _frames: usize, _format: Format) {
                panic!("a broken sink");
            }
            fn silence(&mut self, _frames: usize, _format: Format) {}
        }
        let format = Format { sample_rate: 48_000, channels: 2, sample_format: SampleFormat::F32 };
        let shape = StreamShape { device_rate: 48_000, format, packet_frames: 512 };
        let shared = Arc::new(Shared::default());
        let link = Link::new();
        let packets = Packets::new(shape, &CaptureOptions::default(), Box::new(Broken), shared.clone());
        *link.packets.lock().unwrap() = Some(packets);
        let at = StreamInstant::new(1, 0);
        let info = InputCallbackInfo::new(InputStreamTimestamp { callback: at, capture: at });
        // The second one is not delivered any more
        link.packet(&[0.5; 1024], &info, &shared);
        link.packet(&[0.5; 1024], &info, &shared);
        assert_eq!(watch(&link, &shared, shape.period(), |_| None), Some(EndReason::Panicked));
        assert_eq!(shared.frames.load(Ordering::Relaxed), 0);
    }
}
