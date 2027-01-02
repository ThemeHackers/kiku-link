//! A PipeWire output stream: finding the device, playing until told to stop
//! or until the device is lost.
//!
//! PipeWire converts from the stream's rate and channels to the device's, so
//! a stream runs at the rate of its audio. The samples are 32-bit float.
//!
//! - The default output device (an empty ID): the stream names no device, so
//!   the session manager moves it along when the default changes.
//! - A chosen device: the stream stays with it and ends when the device goes
//!   away.
//! - BlueCaster's own microphone ([`OWN_MICROPHONE`]): the stream is an input
//!   device, which applications record. It goes away with the stream, also
//!   when BlueCaster crashes.
//!
//! PipeWire asks for the audio on a real-time thread of its own. While it
//! does not ask (no device to play to, nobody records from the microphone), the thread that
//! opened the stream takes the audio by the clock and drops it. So a queue
//! behind the stream stays at its level, and nothing old plays later.
//!
//! Tested against a PipeWire session with silent devices only, not yet on a
//! desktop with a sound card.

use std::cell::{Cell, RefCell};
use std::io::Cursor;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use audio_devices::{
    CaptureError, OWN_DEVICE, OWN_DEVICE_NAME, OWN_MICROPHONE, OWN_MICROPHONE_NAME, capture_node, mix_rate,
};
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

use crate::link::{End, Link, MAX_FRAMES};
use crate::render::RenderError;

/// How often the thread looks at the stop flag and for a stream that is not
/// asked for audio
const WAKE: Duration = Duration::from_millis(10);
/// The packet asked for, in frames at [`LATENCY_RATE`]: about 10 ms, the
/// period of a render on Windows. PipeWire's default is twice that.
const PACKET_FRAMES: u32 = 512;
const LATENCY_RATE: u32 = 48_000;
/// The core object's ID in PipeWire's error events
const CORE_ID: u32 = 0;
/// The connection to PipeWire is gone (EPIPE)
const CONNECTION_LOST: i32 = -32;

impl RenderError {
    fn from_devices(e: CaptureError) -> RenderError {
        match e {
            CaptureError::NoDevice => RenderError::NoDevice,
            CaptureError::NoAudioServer => RenderError::NoAudioServer,
            CaptureError::DeviceNotFound(id) => RenderError::DeviceNotFound(id),
            e => RenderError::PipeWire { context: "reading the audio devices", message: e.to_string() },
        }
    }

    fn from_pipewire(context: &'static str, e: &pipewire::Error) -> RenderError {
        RenderError::PipeWire { context, message: e.to_string() }
    }

    /// The error for a log line: without the device ID that
    /// [`RenderError::DeviceNotFound`] holds
    pub(crate) fn for_log(&self) -> String {
        match self {
            RenderError::DeviceNotFound(_) => "audio output device not found".into(),
            e => e.to_string(),
        }
    }
}

/// What the stream is
#[derive(Clone, Debug, PartialEq, Eq)]
enum Kind {
    /// Plays to the default output device, whichever it is
    Default,
    Chosen(String),
    /// Is BlueCaster's own input device
    Microphone,
}

/// An output device that is there
pub(crate) struct Output {
    kind: Kind,
    /// Frames at [`LATENCY_RATE`] PipeWire asks for at a time, at most
    packet_frames: u32,
}

impl Output {
    /// The output device with the node name `device_id` (empty: the default
    /// one)
    pub fn find(device_id: &str) -> Result<Output, RenderError> {
        let (kind, looked_up) = match device_id {
            "" => (Kind::Default, None),
            // It exists once the stream runs. The other device of
            // BlueCaster's own has the same least quantum.
            OWN_MICROPHONE => (Kind::Microphone, Some(OWN_DEVICE)),
            id => (Kind::Chosen(id.to_owned()), Some(id)),
        };
        let node = capture_node(looked_up).map_err(RenderError::from_devices)?;
        Ok(Output { kind, packet_frames: PACKET_FRAMES.max(node.least_quantum) })
    }

    /// The rate PipeWire mixes at: a stream at this rate is not converted
    pub fn mix_rate(&self) -> u32 {
        let id = match &self.kind {
            Kind::Default | Kind::Microphone => None,
            Kind::Chosen(id) => Some(id.as_str()),
        };
        mix_rate(id).unwrap_or(LATENCY_RATE)
    }

    /// The channels `fill` writes: front left and right, which PipeWire puts
    /// on the device's, or
    /// the microphone's only one
    pub fn channels(&self) -> usize {
        if self.kind == Kind::Microphone { 1 } else { 2 }
    }

    /// The time between two questions for audio
    pub fn period(&self) -> Duration {
        Duration::from_secs(u64::from(self.packet_frames)) / LATENCY_RATE
    }

    /// Plays at `rate` until `go_on` returns false (Ok(None)) or the stream
    /// ends by itself (Ok(Some)). Err: it did not start.
    ///
    /// `fill` fills each buffer (interleaved, in
    /// [`channels`](Self::channels)), mostly on PipeWire's real-time thread,
    /// so it must not block or allocate. `started` is called once the stream
    /// is there, `go_on` every [`WAKE`] or so.
    pub fn play(
        &self,
        rate: u32,
        fill: impl FnMut(&mut [f32]) + Send + 'static,
        started: impl FnOnce() + 'static,
        go_on: impl FnMut() -> bool + 'static,
    ) -> Result<Option<End>, RenderError> {
        pipewire::init();
        let main_loop = MainLoopRc::new(None).map_err(|e| RenderError::from_pipewire("starting PipeWire", &e))?;
        let context = context(&main_loop).map_err(|e| RenderError::from_pipewire("starting PipeWire", &e))?;
        let core = context.connect_rc(None).map_err(|_| RenderError::NoAudioServer)?;
        let link = Arc::new(Link::new(rate, self.channels(), self.period() * 3, Box::new(fill)));
        let core_link = link.clone();
        let _core_listener = core
            .add_listener_local()
            .error(move |id, _, code, _| {
                if id == CORE_ID && code == CONNECTION_LOST {
                    core_link.end(End::PipeWireGone);
                }
            })
            .register();

        let failed = |e: pipewire::Error| RenderError::from_pipewire("opening the audio output", &e);
        let stream = StreamBox::new(&core, "BlueCaster", self.properties()).map_err(failed)?;
        // Two listeners: the questions come on another thread than the
        // states, and a listener's callbacks share their data
        let data_link = link.clone();
        let usual = (self.period().as_secs_f64() * f64::from(rate)).ceil() as usize;
        let data_listener = stream
            .add_local_listener::<()>()
            .process(move |stream, ()| give(stream, usual, &data_link))
            .register()
            .map_err(failed)?;
        let is_ready = Rc::new(Cell::new(false));
        let (state_link, state_ready, mut started) = (link.clone(), is_ready.clone(), Some(started));
        let chosen = matches!(self.kind, Kind::Chosen(_));
        let state_listener = stream
            .add_local_listener::<()>()
            .state_changed(move |_, (), _, state| match state {
                StreamState::Paused | StreamState::Streaming => {
                    if let Some(started) = started.take() {
                        state_ready.set(true);
                        started();
                    }
                }
                // The session manager ends a stream whose chosen device went
                // away with an error ("target not found")
                StreamState::Error(message) if chosen && state_ready.get() => {
                    tracing::debug!("audio output: PipeWire ended the stream: {message}");
                    state_link.end(End::DeviceGone);
                }
                StreamState::Error(message) => state_link.end(End::Failed(message)),
                StreamState::Unconnected => state_link.end(End::DeviceGone),
                StreamState::Connecting => {}
            })
            .register()
            .map_err(failed)?;

        let format = self.format_param(rate)?;
        let param = Pod::from_bytes(&format).ok_or_else(|| unsupported(rate))?;
        let mut flags = StreamFlags::MAP_BUFFERS | StreamFlags::RT_PROCESS;
        if self.kind != Kind::Microphone {
            flags |= StreamFlags::AUTOCONNECT;
        }
        stream.connect(Direction::Output, None, flags, &mut [param]).map_err(failed)?;

        let (tick_link, weak_loop, go_on) = (link.clone(), main_loop.downgrade(), RefCell::new(go_on));
        let timer = main_loop.loop_().add_timer(move |_| {
            if !(go_on.borrow_mut())() || tick_link.end.get().is_some() {
                if let Some(l) = weak_loop.upgrade() {
                    l.quit();
                }
                return;
            }
            tick_link.idle();
        });
        timer
            .update_timer(Some(WAKE), Some(WAKE))
            .into_result()
            .map_err(|e| RenderError::PipeWire { context: "the audio output's timer", message: e.to_string() })?;
        main_loop.run();

        // The disconnect waits for the real-time thread to let go of the
        // stream; only then may its listener go. It must not count as the
        // stream's end when the stream was stopped.
        drop(state_listener);
        let _ = stream.disconnect();
        drop(data_listener);
        match link.end.get() {
            Some(End::Failed(message)) if !is_ready.get() => {
                Err(RenderError::PipeWire { context: "opening the audio output", message: message.clone() })
            }
            end => Ok(end.cloned()),
        }
    }

    fn properties(&self) -> PropertiesBox {
        let mut p = PropertiesBox::new();
        p.insert("application.name", OWN_DEVICE_NAME);
        p.insert("node.latency", format!("{}/{LATENCY_RATE}", self.packet_frames));
        if self.kind == Kind::Microphone {
            p.insert("media.class", "Audio/Source");
            p.insert("node.name", OWN_MICROPHONE);
            p.insert("node.description", OWN_MICROPHONE_NAME);
            p.insert("node.virtual", "true");
            return p;
        }
        // The front pair only, as on the other systems
        p.insert("channelmix.upmix", "false");
        p.insert("media.type", "Audio");
        p.insert("media.category", "Playback");
        p.insert("node.name", "bluecaster-playback");
        p.insert("node.description", "BlueCaster playback");
        // The device is the one chosen in BlueCaster, not one remembered from
        // another time. A volume set for BlueCaster is remembered.
        p.insert("state.restore-target", "false");
        if let Kind::Chosen(name) = &self.kind {
            p.insert("target.object", name.as_str());
            // End when the device goes away instead of playing to another one
            p.insert("node.dont-reconnect", "true");
            p.insert("node.dont-fallback", "true");
        }
        p
    }

    /// The one format the stream offers, as PipeWire reads it
    fn format_param(&self, rate: u32) -> Result<Vec<u8>, RenderError> {
        let mut info = AudioInfoRaw::new();
        info.set_format(AudioFormat::F32LE);
        info.set_rate(rate);
        info.set_channels(self.channels() as u32);
        let mut position = info.position();
        let names: &[u32] = match self.channels() {
            1 => &[spa::SPA_AUDIO_CHANNEL_MONO],
            _ => &[spa::SPA_AUDIO_CHANNEL_FL, spa::SPA_AUDIO_CHANNEL_FR],
        };
        position[..names.len()].copy_from_slice(names);
        info.set_position(position);
        let object = Value::Object(Object {
            type_: SpaTypes::ObjectParamFormat.as_raw(),
            id: ParamType::EnumFormat.as_raw(),
            properties: info.into(),
        });
        let (cursor, _) = PodSerializer::serialize(Cursor::new(Vec::new()), &object).map_err(|_| unsupported(rate))?;
        Ok(cursor.into_inner())
    }
}

fn unsupported(rate: u32) -> RenderError {
    RenderError::PipeWire { context: "opening the audio output", message: format!("{rate} Hz is not possible") }
}

/// Fills the stream's next buffer. `usual`: the frames when PipeWire does not
/// say how many it needs.
fn give(stream: &Stream, usual: usize, link: &Link) {
    let Some(mut buffer) = stream.dequeue_buffer() else { return };
    let asked = usize::try_from(buffer.requested()).unwrap_or(MAX_FRAMES);
    let Some(data) = buffer.datas_mut().first_mut() else { return };
    let frame = link.channels * size_of::<f32>();
    let mut size = 0;
    if let Some(bytes) = data.data() {
        let frames = if asked == 0 { usual } else { asked }.min(bytes.len() / frame).min(MAX_FRAMES);
        if link.packet(frames, &mut bytes[..frames * frame]) {
            size = frames * frame;
        }
    }
    let chunk = data.chunk_mut();
    *chunk.offset_mut() = 0;
    *chunk.stride_mut() = frame as i32;
    *chunk.size_mut() = size as u32;
}

/// PipeWire's context, set up so that its thread for the audio is a real-time
/// one (as in audio-capture): with the usual configuration, version 1.0
/// leaves that thread a normal one. A PipeWire without the file gets the
/// usual one.
fn context(main_loop: &MainLoopRc) -> Result<ContextRc, pipewire::Error> {
    let mut real_time = PropertiesBox::new();
    real_time.insert("config.name", "client-rt.conf");
    ContextRc::new(main_loop, Some(real_time)).or_else(|_| ContextRc::new(main_loop, None))
}

// What needs a running PipeWire is in tests/pipewire.rs
#[cfg(test)]
mod tests {
    use super::*;

    fn output(kind: Kind) -> Output {
        Output { kind, packet_frames: PACKET_FRAMES }
    }

    #[test]
    fn only_a_chosen_device_is_named() {
        let get = |kind, key: &str| output(kind).properties().get(key).map(str::to_owned);
        assert_eq!(get(Kind::Default, "target.object"), None);
        assert_eq!(get(Kind::Default, "node.dont-reconnect"), None);
        assert_eq!(get(Kind::Default, "node.latency").as_deref(), Some("512/48000"));
        assert_eq!(get(Kind::Chosen("x".into()), "target.object").as_deref(), Some("x"));
        assert_eq!(get(Kind::Chosen("x".into()), "node.dont-reconnect").as_deref(), Some("true"));
        assert_eq!(get(Kind::Microphone, "media.class").as_deref(), Some("Audio/Source"));
        assert_eq!(get(Kind::Microphone, "target.object"), None);
    }

    #[test]
    fn the_format_has_the_rate_of_the_audio() {
        let bytes = output(Kind::Default).format_param(16_000).unwrap();
        let mut info = AudioInfoRaw::new();
        info.parse(Pod::from_bytes(&bytes).unwrap()).unwrap();
        assert_eq!((info.rate(), info.channels(), info.format()), (16_000, 2, AudioFormat::F32LE));
        assert_eq!(info.position()[..2], [spa::SPA_AUDIO_CHANNEL_FL, spa::SPA_AUDIO_CHANNEL_FR]);
        let bytes = output(Kind::Microphone).format_param(16_000).unwrap();
        info.parse(Pod::from_bytes(&bytes).unwrap()).unwrap();
        assert_eq!((info.channels(), info.position()[0]), (1, spa::SPA_AUDIO_CHANNEL_MONO));
    }
}
