//! BlueCaster's own microphone: an input device of the system's on which
//! applications record the headphones' microphone.
//!
//! The device is there while an [`OwnMicrophone`] is held, silent unless one
//! plays to it ([`OwnMicrophone::play`]). So it can be there before the
//! headphones' microphone is on, which an application has to be able to
//! choose first, and [`OwnMicrophone::recorders`] tells when to turn it on.
//! The device stays the same one all the while: the application keeps
//! recording from it as the headphones' microphone comes and goes.
//!
//! It is a PipeWire stream. PipeWire asks for the audio on a real-time thread
//! of its own. While nobody records it does not ask, and the thread that
//! holds the stream takes the audio by the clock and drops it, so nothing old
//! is left for the next recording.
//!
//! Tested in a PipeWire session of the tests' own, not yet on a desktop.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::io::Cursor;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use pipewire::context::ContextRc;
use pipewire::loop_::Timeout;
use pipewire::main_loop::MainLoopRc;
use pipewire::node::{Node, NodeChangeMask, NodeListener, NodeState};
use pipewire::properties::PropertiesBox;
use pipewire::registry::{GlobalObject, RegistryRc};
use pipewire::spa::param::ParamType;
use pipewire::spa::param::audio::{AudioFormat, AudioInfoRaw};
use pipewire::spa::pod::serialize::PodSerializer;
use pipewire::spa::pod::{Object, Pod, Value};
use pipewire::spa::sys as spa;
use pipewire::spa::utils::dict::DictRef;
use pipewire::spa::utils::{Direction, SpaTypes};
use pipewire::stream::{Stream, StreamBox, StreamFlags, StreamState};
use pipewire::types::ObjectType;

use crate::devices::{OWN_DEVICE_NAME, OWN_MICROPHONE, OWN_MICROPHONE_NAME};
use crate::{CaptureError, watch};

const LOG_TARGET: &str = "audio_capture::devices";
/// The rate of the device: mono, 32-bit float
pub const OWN_MICROPHONE_RATE: u32 = 48_000;
/// The packet asked for: about 10 ms. PipeWire's default is twice that.
const PACKET_FRAMES: u32 = 512;
/// The most frames given at once: PipeWire's largest quantum
const MAX_FRAMES: usize = 8192;
/// How long the start may take
const START: Duration = Duration::from_secs(3);
/// How often the thread looks whether PipeWire asks for what is played
const WAKE: Duration = Duration::from_millis(10);
/// The least time without a question that counts as nobody recording
const QUIET: Duration = Duration::from_millis(100);
/// The core object's ID in PipeWire's error events
const CORE_ID: u32 = 0;
/// The connection to PipeWire is gone (EPIPE)
const CONNECTION_LOST: i32 = -32;

/// Fills a block of mono samples. It runs on a real-time thread, so it must
/// not block or allocate.
type Fill = Box<dyn FnMut(&mut [f32]) + Send>;

/// The one there is now
static SHOWN: Mutex<Weak<Device>> = Mutex::new(Weak::new());

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// BlueCaster's own microphone. All that are held are the same device, which
/// goes away with the last one.
#[derive(Clone)]
pub struct OwnMicrophone(Arc<Device>);

impl std::fmt::Debug for OwnMicrophone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OwnMicrophone").field("ended", &self.ended()).field("recorded", &self.recorded()).finish()
    }
}

impl OwnMicrophone {
    /// The device that is there, or a new one. Waits until it is.
    pub fn hold() -> Result<OwnMicrophone, CaptureError> {
        let mut shown = lock(&SHOWN);
        if let Some(device) = shown.upgrade().filter(|d| !d.shared.ended.load(Ordering::Acquire)) {
            return Ok(OwnMicrophone(device));
        }
        let device = Arc::new(Device::start()?);
        *shown = Arc::downgrade(&device);
        Ok(OwnMicrophone(device))
    }

    /// The one that is there, if any
    pub(crate) fn shown() -> Option<OwnMicrophone> {
        lock(&SHOWN).upgrade().map(OwnMicrophone)
    }

    /// Plays `fill` ([`OWN_MICROPHONE_RATE`], mono) to whoever records, until
    /// the answer is dropped. It takes the place of what played before.
    pub fn play(&self, fill: impl FnMut(&mut [f32]) + Send + 'static) -> Played {
        let shared = &self.0.shared;
        let number = shared.played.fetch_add(1, Ordering::Relaxed) + 1;
        let feed = Feed { number, fill: Box::new(fill), idle: None };
        shared.asked_us.store(shared.now_us(), Ordering::Relaxed);
        // Not dropped under the lock: the real-time thread takes it
        let before = lock(&shared.feed).replace(feed);
        drop(before);
        let _ = self.0.tell.send(Tell::Playing);
        Played { microphone: self.clone(), number }
    }

    /// An application records. A volume meter does not count.
    pub fn recorded(&self) -> bool {
        !self.ended() && self.0.shared.recorded.load(Ordering::Acquire)
    }

    /// The applications that record, for the log
    pub fn recorders(&self) -> Vec<String> {
        if self.ended() { Vec::new() } else { lock(&self.0.shared.recorders).clone() }
    }

    /// PipeWire went away and the device with it. [`OwnMicrophone::hold`]
    /// makes a new one.
    pub fn ended(&self) -> bool {
        self.0.shared.ended.load(Ordering::Acquire)
    }
}

/// What plays to the microphone, which is silent again once this is dropped
#[derive(Debug)]
pub struct Played {
    microphone: OwnMicrophone,
    number: u64,
}

impl Played {
    pub fn microphone(&self) -> &OwnMicrophone {
        &self.microphone
    }
}

impl Drop for Played {
    fn drop(&mut self) {
        let mut feed = lock(&self.microphone.0.shared.feed);
        let own = feed.as_ref().is_some_and(|f| f.number == self.number);
        let gone = if own { feed.take() } else { None };
        drop(feed);
        drop(gone);
    }
}

struct Feed {
    number: u64,
    fill: Fill,
    /// While PipeWire does not ask: since when (µs since `Shared::started`)
    /// and the frames taken since
    idle: Option<(u64, u64)>,
}

/// Between PipeWire's real-time thread, the thread that holds the stream and
/// the owners
struct Shared {
    /// What plays. The real-time thread never waits for it: the others hold
    /// it for a moment only, and a packet that comes just then is silent.
    feed: Mutex<Option<Feed>>,
    /// How many have played so far
    played: AtomicU64,
    /// Time zero of `asked_us` and `Feed::idle`
    started: Instant,
    /// When PipeWire asked last
    asked_us: AtomicU64,
    recorded: AtomicBool,
    recorders: Mutex<Vec<String>>,
    ended: AtomicBool,
}

impl Shared {
    fn new() -> Shared {
        Shared {
            feed: Mutex::new(None),
            played: AtomicU64::new(0),
            started: Instant::now(),
            asked_us: AtomicU64::new(0),
            recorded: AtomicBool::new(false),
            recorders: Mutex::new(Vec::new()),
            ended: AtomicBool::new(false),
        }
    }

    fn now_us(&self) -> u64 {
        self.started.elapsed().as_micros() as u64
    }

    /// The next of what plays into `samples`, silence without any
    fn packet(&self, samples: &mut [f32]) {
        self.asked_us.store(self.now_us(), Ordering::Relaxed);
        if let Ok(mut feed) = self.feed.try_lock()
            && let Some(feed) = feed.as_mut()
        {
            feed.idle = None;
            // A panic must not unwind into PipeWire
            if catch_unwind(AssertUnwindSafe(|| (feed.fill)(samples))).is_ok() {
                return;
            }
        }
        samples.fill(0.0);
    }

    /// Takes what is due and drops it once PipeWire has not asked for
    /// [`QUIET`]. False: nothing plays.
    fn idle_at(&self, now: u64, scratch: &mut [f32]) -> bool {
        let Ok(mut feed) = self.feed.try_lock() else { return true };
        let Some(feed) = feed.as_mut() else { return false };
        let asked = self.asked_us.load(Ordering::Relaxed);
        if now.saturating_sub(asked) < QUIET.as_micros() as u64 {
            return true;
        }
        let (since, taken) = feed.idle.unwrap_or((asked, 0));
        let due = now.saturating_sub(since) * u64::from(OWN_MICROPHONE_RATE) / 1_000_000;
        feed.idle = Some((since, due.max(taken)));
        let mut left = due.saturating_sub(taken) as usize;
        while left > 0 {
            let block = left.min(scratch.len());
            if catch_unwind(AssertUnwindSafe(|| (feed.fill)(&mut scratch[..block]))).is_err() {
                return true;
            }
            left -= block;
        }
        true
    }
}

enum Tell {
    /// Something plays: it is taken by the clock while nobody records
    Playing,
    End,
}

/// The device: the thread that holds its stream
struct Device {
    shared: Arc<Shared>,
    tell: pipewire::channel::Sender<Tell>,
    thread: Option<JoinHandle<()>>,
}

impl Device {
    fn start() -> Result<Device, CaptureError> {
        // Without PipeWire this says so at once, and it knows the packets
        let packet = PACKET_FRAMES.max(watch::devices()?.least_quantum());
        let shared = Arc::new(Shared::new());
        let (tell, told) = pipewire::channel::channel();
        let (ready, started) = mpsc::sync_channel(1);
        let its = shared.clone();
        let thread = std::thread::Builder::new()
            .name("own-microphone".into())
            .spawn(move || {
                // Also when the thread panics
                struct Ended(Arc<Shared>);
                impl Drop for Ended {
                    fn drop(&mut self) {
                        self.0.ended.store(true, Ordering::Release);
                    }
                }
                let its = Ended(its);
                if let Err(e) = run(&its.0, packet, told, &ready) {
                    let _ = ready.try_send(Err(e));
                }
            })
            .map_err(|e| CaptureError::Thread(e.to_string()))?;
        // Its drop ends the thread, also after a failure
        let device = Device { shared, tell, thread: Some(thread) };
        match started.recv_timeout(START) {
            Ok(Ok(())) => {
                tracing::debug!(target: LOG_TARGET, "own microphone: there");
                Ok(device)
            }
            Ok(Err(e)) => Err(e),
            Err(mpsc::RecvTimeoutError::Timeout) => Err(CaptureError::Timeout("adding the microphone")),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(CaptureError::ThreadGone),
        }
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        let _ = self.tell.send(Tell::End);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Body of the thread: until told to end, or PipeWire goes away
fn run(
    shared: &Arc<Shared>,
    packet: u32,
    told: pipewire::channel::Receiver<Tell>,
    ready: &mpsc::SyncSender<Result<(), CaptureError>>,
) -> Result<(), CaptureError> {
    let failed = |e: pipewire::Error| failure(e.to_string());
    pipewire::init();
    let main_loop = MainLoopRc::new(None).map_err(failed)?;
    let context = context(&main_loop).map_err(failed)?;
    let core = context.connect_rc(None).map_err(|_| CaptureError::NoAudioServer)?;
    let end = Rc::new(Cell::new(false));
    let lost = end.clone();
    let _core_listener = core
        .add_listener_local()
        .error(move |id, _, code, _| {
            if id == CORE_ID && code == CONNECTION_LOST {
                lost.set(true);
            }
        })
        .register();
    let registry = core.get_registry_rc().map_err(failed)?;
    let recording = Rc::new(Recording::new(registry.clone(), shared.clone()));
    let (added, removed) = (Rc::downgrade(&recording), Rc::downgrade(&recording));
    let _registry_listener = registry
        .add_listener_local()
        .global(move |object| {
            if let Some(r) = added.upgrade() {
                r.added(object);
            }
        })
        .global_remove(move |id| {
            if let Some(r) = removed.upgrade() {
                r.removed(id);
            }
        })
        .register();

    let stream = StreamBox::new(&core, OWN_DEVICE_NAME, properties(packet)).map_err(failed)?;
    // Two listeners: the questions come on another thread than the states,
    // and a listener's callbacks share their data
    let asked = shared.clone();
    let mut samples = vec![0.0f32; MAX_FRAMES];
    let data_listener = stream
        .add_local_listener::<()>()
        .process(move |stream, ()| give(stream, packet as usize, &mut samples, &asked))
        .register()
        .map_err(failed)?;
    let (own, its_ready, on_end) = (recording.clone(), ready.clone(), end.clone());
    let is_ready = Cell::new(false);
    let state_listener = stream
        .add_local_listener::<()>()
        .state_changed(move |stream, (), _, state| match state {
            StreamState::Paused | StreamState::Streaming => {
                own.own_node(stream.node_id());
                if !is_ready.replace(true) {
                    let _ = its_ready.try_send(Ok(()));
                }
            }
            StreamState::Error(message) => {
                if is_ready.get() {
                    tracing::warn!(target: LOG_TARGET, "own microphone: PipeWire ended it: {message}");
                } else {
                    let _ = its_ready.try_send(Err(failure(message)));
                }
                on_end.set(true);
            }
            StreamState::Unconnected => on_end.set(true),
            StreamState::Connecting => {}
        })
        .register()
        .map_err(failed)?;
    let format = format_param()?;
    let param = Pod::from_bytes(&format).ok_or_else(|| failure("no format".into()))?;
    let flags = StreamFlags::MAP_BUFFERS | StreamFlags::RT_PROCESS;
    stream.connect(Direction::Output, None, flags, &mut [param]).map_err(failed)?;

    let playing = Rc::new(Cell::new(false));
    let (told_end, told_playing) = (end.clone(), playing.clone());
    let _told = told.attach(main_loop.loop_(), move |tell| match tell {
        Tell::Playing => told_playing.set(true),
        Tell::End => told_end.set(true),
    });
    let mut scratch = vec![0.0f32; MAX_FRAMES];
    while !end.get() {
        // It wakes up on its own only while something plays
        let timeout = if playing.get() { Timeout::Finite(WAKE) } else { Timeout::Infinite };
        main_loop.loop_().iterate(timeout);
        if playing.get() {
            playing.set(shared.idle_at(shared.now_us(), &mut scratch));
        }
    }

    // The disconnect waits for the real-time thread to let go of the stream;
    // only then may its listener go
    drop(state_listener);
    let _ = stream.disconnect();
    drop(data_listener);
    Ok(())
}

fn failure(message: String) -> CaptureError {
    CaptureError::Wasapi { context: "adding the microphone", message }
}

/// PipeWire's context, set up so that its thread for the audio is a real-time
/// one (as in audio-capture and audio-render)
fn context(main_loop: &MainLoopRc) -> Result<ContextRc, pipewire::Error> {
    let mut real_time = PropertiesBox::new();
    real_time.insert("config.name", "client-rt.conf");
    ContextRc::new(main_loop, Some(real_time)).or_else(|_| ContextRc::new(main_loop, None))
}

fn properties(packet: u32) -> PropertiesBox {
    let mut p = PropertiesBox::new();
    p.insert("application.name", OWN_DEVICE_NAME);
    p.insert("media.class", "Audio/Source");
    p.insert("node.name", OWN_MICROPHONE);
    p.insert("node.description", OWN_MICROPHONE_NAME);
    p.insert("node.virtual", "true");
    p.insert("node.latency", format!("{packet}/{OWN_MICROPHONE_RATE}"));
    p
}

/// The one format of the stream, as PipeWire reads it
fn format_param() -> Result<Vec<u8>, CaptureError> {
    let mut info = AudioInfoRaw::new();
    info.set_format(AudioFormat::F32LE);
    info.set_rate(OWN_MICROPHONE_RATE);
    info.set_channels(1);
    let mut position = info.position();
    position[0] = spa::SPA_AUDIO_CHANNEL_MONO;
    info.set_position(position);
    let object = Value::Object(Object {
        type_: SpaTypes::ObjectParamFormat.as_raw(),
        id: ParamType::EnumFormat.as_raw(),
        properties: info.into(),
    });
    let written = PodSerializer::serialize(Cursor::new(Vec::new()), &object);
    written.map(|(cursor, _)| cursor.into_inner()).map_err(|e| failure(format!("{e:?}")))
}

/// Fills the stream's next buffer. `usual`: the frames when PipeWire does not
/// say how many it needs.
fn give(stream: &Stream, usual: usize, samples: &mut [f32], shared: &Shared) {
    let Some(mut buffer) = stream.dequeue_buffer() else { return };
    let asked = usize::try_from(buffer.requested()).unwrap_or(MAX_FRAMES);
    let Some(data) = buffer.datas_mut().first_mut() else { return };
    let mut frames = 0;
    if let Some(bytes) = data.data() {
        let bytes = bytes.as_chunks_mut::<4>().0;
        frames = if asked == 0 { usual } else { asked }.min(bytes.len()).min(samples.len());
        shared.packet(&mut samples[..frames]);
        for (to, sample) in bytes.iter_mut().zip(&samples[..frames]) {
            *to = sample.to_le_bytes();
        }
    }
    let chunk = data.chunk_mut();
    *chunk.offset_mut() = 0;
    *chunk.stride_mut() = size_of::<f32>() as i32;
    *chunk.size_mut() = (frames * size_of::<f32>()) as u32;
}

// ---- Who records --------------------------------------------------------------

/// A node the microphone is connected to
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Reader {
    name: String,
    /// It takes the audio: an application that only keeps the device open
    /// does not
    runs: bool,
    /// It shows the level, as the desktop's sound settings do while they are
    /// open
    meter: bool,
}

impl Reader {
    /// Takes over what PipeWire says of the node: its properties only when
    /// they changed
    fn update(&mut self, props: Option<&DictRef>, runs: bool) {
        self.runs = runs;
        let Some(props) = props else { return };
        let get = |key| props.get(key).filter(|v| !v.is_empty());
        self.name = get("application.name").or_else(|| get("node.name")).unwrap_or("?").to_owned();
        self.meter = ["stream.monitor", "resample.peaks"].into_iter().any(|key| get(key) == Some("true"));
    }
}

/// The links of the system and what is known of the nodes behind the
/// microphone's
#[derive(Debug, Default)]
struct Readers {
    /// The microphone's node, once there
    own: Option<u32>,
    /// link -> (the node it comes from, the node it goes to)
    links: HashMap<u32, (u32, u32)>,
    known: BTreeMap<u32, Reader>,
}

impl Readers {
    /// The nodes linked to the microphone
    fn linked(&self) -> Vec<u32> {
        let mut nodes: Vec<u32> =
            self.links.values().filter(|(from, _)| Some(*from) == self.own).map(|(_, to)| *to).collect();
        nodes.sort_unstable();
        nodes.dedup();
        nodes
    }

    /// The names of those that record
    fn recording(&self) -> Vec<String> {
        let readers = self.linked().into_iter().filter_map(|n| self.known.get(&n));
        readers.filter(|r| r.runs && !r.meter).map(|r| r.name.clone()).collect()
    }
}

/// Follows who records, on the thread of the stream
struct Recording {
    registry: RegistryRc,
    shared: Arc<Shared>,
    readers: Rc<RefCell<Readers>>,
    nodes: RefCell<HashMap<u32, GlobalObject<PropertiesBox>>>,
    /// Those of the nodes linked to the microphone. A listener goes before
    /// its node.
    bound: RefCell<HashMap<u32, (NodeListener, Node)>>,
}

impl Recording {
    fn new(registry: RegistryRc, shared: Arc<Shared>) -> Recording {
        Recording { registry, shared, readers: Rc::default(), nodes: RefCell::default(), bound: RefCell::default() }
    }

    fn own_node(&self, id: u32) {
        self.readers.borrow_mut().own = Some(id);
        self.follow();
    }

    fn added(&self, object: &GlobalObject<&DictRef>) {
        match object.type_ {
            ObjectType::Node => {
                self.nodes.borrow_mut().insert(object.id, object.to_owned());
            }
            ObjectType::Link => {
                let end = |key| object.props?.get(key)?.parse::<u32>().ok();
                let Some(link) = end("link.output.node").zip(end("link.input.node")) else { return };
                self.readers.borrow_mut().links.insert(object.id, link);
            }
            _ => return,
        }
        self.follow();
    }

    fn removed(&self, id: u32) {
        self.nodes.borrow_mut().remove(&id);
        self.readers.borrow_mut().links.remove(&id);
        self.follow();
    }

    /// Listens to the nodes linked to the microphone, and to no other
    fn follow(&self) {
        let linked = self.readers.borrow().linked();
        let mut bound = self.bound.borrow_mut();
        bound.retain(|id, _| linked.contains(id));
        self.readers.borrow_mut().known.retain(|id, _| linked.contains(id));
        for id in linked {
            if bound.contains_key(&id) {
                continue;
            }
            let nodes = self.nodes.borrow();
            let Some(node) = nodes.get(&id).and_then(|object| self.registry.bind::<Node, _>(object).ok()) else {
                continue;
            };
            let (readers, shared) = (self.readers.clone(), self.shared.clone());
            let listener = node
                .add_listener_local()
                .info(move |info| {
                    let runs = matches!(info.state(), NodeState::Running);
                    let props = info.props().filter(|_| info.change_mask().contains(NodeChangeMask::PROPS));
                    readers.borrow_mut().known.entry(id).or_default().update(props, runs);
                    tell(&readers.borrow(), &shared);
                })
                .register();
            bound.insert(id, (listener, node));
        }
        tell(&self.readers.borrow(), &self.shared);
    }
}

fn tell(readers: &Readers, shared: &Shared) {
    let names = readers.recording();
    let some = !names.is_empty();
    *lock(&shared.recorders) = names;
    shared.recorded.store(some, Ordering::Release);
}

// With PipeWire: tests/pipewire.rs
#[cfg(test)]
mod tests {
    use super::*;

    fn reader(name: &str, runs: bool, meter: bool) -> Reader {
        Reader { name: name.into(), runs, meter }
    }

    #[test]
    fn who_takes_the_audio_records() {
        let known = [
            (20, reader("call", true, false)),
            (21, reader("settings", true, true)),
            (22, reader("paused", false, false)),
            (23, reader("of another device", true, false)),
        ];
        let links = [(1, (10, 20)), (2, (10, 21)), (3, (10, 22)), (4, (11, 23)), (5, (10, 20))];
        let mut r = Readers { own: None, links: links.into(), known: known.into() };
        assert!(r.recording().is_empty(), "the microphone's node is not there yet");
        r.own = Some(10);
        assert_eq!(r.linked(), [20, 21, 22]);
        assert_eq!(r.recording(), ["call"]);
        r.links.retain(|_, (_, to)| *to != 20);
        assert!(r.recording().is_empty());
    }

    #[test]
    fn a_level_meter_is_known_by_its_properties() {
        let made = |pairs: &[(&str, &str)]| {
            let mut p = PropertiesBox::new();
            for (k, v) in pairs {
                p.insert(*k, *v);
            }
            let mut r = Reader::default();
            r.update(Some(p.dict()), true);
            r
        };
        assert_eq!(made(&[("application.name", "Call"), ("node.name", "x")]), reader("Call", true, false));
        assert_eq!(made(&[("node.name", "x"), ("stream.monitor", "false")]), reader("x", true, false));
        assert!(made(&[("stream.monitor", "true")]).meter);
        let mut meter = made(&[("node.name", "x"), ("resample.peaks", "true")]);
        // Only its state changed
        meter.update(None, false);
        assert_eq!(meter, reader("x", false, true));
    }

    /// Counts the samples taken
    fn counting(shared: &Shared) -> Arc<AtomicU64> {
        let taken = Arc::new(AtomicU64::new(0));
        let count = taken.clone();
        let fill = move |data: &mut [f32]| {
            count.fetch_add(data.len() as u64, Ordering::Relaxed);
            data.fill(0.5);
        };
        *lock(&shared.feed) = Some(Feed { number: 1, fill: Box::new(fill), idle: None });
        taken
    }

    #[test]
    fn a_packet_is_silent_unless_something_plays() {
        let shared = Shared::new();
        let mut samples = [9.0; 4];
        shared.packet(&mut samples);
        assert_eq!(samples, [0.0; 4]);
        let taken = counting(&shared);
        shared.packet(&mut samples);
        assert_eq!((samples, taken.load(Ordering::Relaxed)), ([0.5; 4], 4));
        // Being changed right now: silent, without waiting
        let held = lock(&shared.feed);
        shared.packet(&mut samples);
        assert_eq!(samples, [0.0; 4]);
        drop(held);
        *lock(&shared.feed) = Some(Feed { number: 2, fill: Box::new(|_| panic!("on purpose")), idle: None });
        samples = [9.0; 4];
        shared.packet(&mut samples);
        assert_eq!(samples, [0.0; 4]);
    }

    #[test]
    fn audio_nobody_records_is_taken_by_the_clock() {
        let shared = Shared::new();
        let mut scratch = [0.0; 100];
        assert!(!shared.idle_at(1_000_000, &mut scratch), "nothing plays");
        let taken = counting(&shared);
        let taken = || taken.load(Ordering::Relaxed);
        assert!(shared.idle_at(99_000, &mut scratch));
        assert_eq!(taken(), 0, "PipeWire may still ask");
        shared.idle_at(100_000, &mut scratch);
        assert_eq!(taken(), 4800);
        shared.idle_at(110_000, &mut scratch);
        assert_eq!(taken(), 5280);
        // PipeWire asks again: its question counts from now
        shared.packet(&mut scratch);
        shared.asked_us.store(2_000_000, Ordering::Relaxed);
        shared.idle_at(2_099_000, &mut scratch);
        assert_eq!(taken(), 5380);
        shared.idle_at(2_100_000, &mut scratch);
        assert_eq!(taken(), 10_180);
    }
}
