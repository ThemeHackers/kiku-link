//! More headphones (developer mode): Windows audio on further headphones at
//! the same time as on the stream's own, over A2DP.
//!
//! The stream's session runs as before. While it streams, each further
//! headphone the user added ([`MultiOut::add`]) gets a thread of its own
//! here: it connects the headphone beside the stream
//! ([`bt_api::Outputs::output_connect`]), lets it negotiate its own codec
//! ([`crate::stream::extra_codec`]: Auto from what it lists), and runs an
//! encode thread ([`Pipeline`]) with its own send queue, ABR and stale-audio
//! drops. All of them are fed from the stream's capture ([`tap_audio`]),
//! converted to float and to the headphone's rate where it differs. The
//! fan-out, its delays, the TWS pair and the budget are the profile-neutral
//! `multi-output` crate's; this module delivers each headphone over A2DP.
//!
//! Alignment: every headphone plays a packet some time after it arrives
//! (the delay it reports, AVDTP Delay Reporting). Those that play sooner get
//! the audio later ([`added_delays`]), so all play together as far as the
//! reports are right; a developer offset per headphone corrects one that is
//! not. The stream's own headphones are delayed too when a further one
//! plays later than they do: the stream then has one pause of that length.
//!
//! One radio carries every stream, so Auto keeps a further headphone's
//! codec modest ([`auto_codec`], [`Budget`]): the stream's codec where it is
//! a modest one (the same codec also plays with about the same delay), else
//! AAC, aptX Adaptive under ABR, aptX or SBC, each at a moderate bit rate;
//! never aptX HD, LDAC or another high-rate codec. One that keeps dropping
//! packets ([`DropWatch`]) steps down once to [`Budget::Low`] (a new
//! connection). A codec chosen for a headphone ([`MultiOut::set_codec`]) is
//! used as it is. Each stream's queue still fills when the radio cannot keep
//! up, and its ABR (where the codec has one) and its stale-audio drops act on
//! it as with a single stream. docs/advanced.md states the limit.
//!
//! A TWS pair ([`MultiOut::add`] with `tws`): the stream's own headphones
//! and one added play as one pair, the stream's on the left and the other
//! on the right ([`Pair`]: swapped, both mono, a shift between the two to a
//! tenth of a millisecond). The one added takes the stream's codec where
//! it lists it, and the stream's processing: the whole capture (every
//! channel, as the stream's encoder gets it), the TWS matrix mixer with its
//! stereo width, EQ, crossfeed, Swap L/R and the mute key. Each one keeps
//! its own volume (AVRCP absolute volume; the one added's AVRCP is kept for
//! it, and its buttons act as the stream's headphones'), moved together
//! while [`Pair::linked`].
//!
//! Channels: each one, the stream's own headphones too, plays the sound in
//! stereo, its left or right channel alone, or both mixed
//! ([`MultiOut::set_pick`]): two speakers as a pair, each one side.
//!
//! None of this runs unless a headphone was added: the stream's capture then
//! goes to its encoder exactly as before.

use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use audio_capture::Format;
use bt_api::Host;
use codec::CodecKind;
use media_queue::stats::LinkStats;
use multi_output::{DropWatch, FanOut, Output};
use pipeline::channels::{MapHandle, Pick};
use pipeline::{BufferPreset, CaptureInput, InputFormat, Pipeline, PipelineConfig, SampleType};

use crate::stream::StreamRequest;
use crate::volume_limit::{Guard, StartHold, held};

pub use multi_output::{Budget, MAX_SHIFT_US, Pair, added_delays, auto_codec};

/// Further headphones beside the stream's at most
pub const MAX_OUTPUTS: usize = bt_api::outputs::MAX_OUTPUTS;
/// The developer offset of a headphone: -500 to 500 ms
pub const MAX_OFFSET_MS: i32 = 500;
/// The pause before a headphone that went away is looked for again
const RETRY: Duration = Duration::from_secs(5);
/// The pause before a headphone connects again for another codec (its
/// link going down first)
const RESTART_PAUSE: Duration = Duration::from_millis(1500);
/// Audio dropped and nothing sent this long: the connection is stuck
const STUCK: Duration = Duration::from_secs(3);
/// How often a headphone's figures are logged and its drops looked at
const WATCH_WINDOW: Duration = Duration::from_secs(5);

/// How a further headphone's codec is picked ([`crate::stream::extra_codec`])
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ExtraPick {
    /// Chosen for it (None: Auto)
    pub choice: Option<CodecKind>,
    /// The stream's own codec
    pub primary: Option<CodecKind>,
    pub budget: Budget,
}

/// What a further headphone is doing
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OutputPhase {
    /// Waiting for the stream to start
    #[default]
    Waiting,
    Connecting,
    Playing,
    /// Not found, gone, or its codec could not be set up; tried again
    Missing,
}

impl OutputPhase {
    pub fn key(self) -> &'static str {
        match self {
            OutputPhase::Waiting => "waiting",
            OutputPhase::Connecting => "connecting",
            OutputPhase::Playing => "playing",
            OutputPhase::Missing => "missing",
        }
    }
}

/// A further headphone as the UI and the command line show it
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OutputStatus {
    pub addr: [u8; 6],
    pub name: String,
    pub phase: OutputPhase,
    /// "SBC, 48 kHz" once it plays
    pub codec: Option<String>,
    pub bitrate_kbps: u32,
    /// The delay it reports, ms
    pub reported_ms: Option<u32>,
    /// The developer offset, ms
    pub offset_ms: i32,
    /// How much later it gets the audio than it would alone, ms
    pub added_ms: u32,
    /// The codec chosen for it (None: Auto)
    pub choice: Option<CodecKind>,
    /// The codecs it lists that can be used, once it connected
    pub codecs: Vec<CodecKind>,
    /// What it plays of the sound
    pub pick: Pick,
    /// It plays as a TWS pair with the stream's own headphones; the pair's
    /// settings
    pub tws: Option<Pair>,
    /// Its absolute volume (0..127) while its AVRCP is up (a TWS pair's)
    pub volume: Option<u8>,
    /// Its slot while connected
    pub slot: Option<usize>,
}

/// What the stream's own headphones play of the sound, read by their
/// encode thread
static PRIMARY_MAP: std::sync::LazyLock<MapHandle> = std::sync::LazyLock::new(MapHandle::default);

/// Classic surround's rear as one stereo device on this adapter: the
/// output it plays from (the whole capture through the mixer's rear)
static CLASSIC_REAR: Mutex<Option<[u8; 6]>> = Mutex::new(None);

/// The output that plays classic surround's rear here (none: no such)
pub fn set_classic_rear(addr: Option<[u8; 6]>) {
    *CLASSIC_REAR.lock().unwrap_or_else(|e| e.into_inner()) = addr;
}

fn classic_rear(addr: [u8; 6]) -> bool {
    *CLASSIC_REAR.lock().unwrap_or_else(|e| e.into_inner()) == Some(addr)
}

/// What the stream's own headphones play, for their encode thread
pub(crate) fn primary_map() -> MapHandle {
    PRIMARY_MAP.clone()
}

struct Worker {
    addr: [u8; 6],
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    fn halt(mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// What a running stream gives the workers
#[derive(Clone)]
struct Attached {
    host: Arc<dyn Host>,
    req: StreamRequest,
    /// The stream's own codec
    codec: CodecKind,
    /// The capture's rate and channels (the encoders' input)
    rate: u32,
    channels: u32,
    /// The capture's own channels and their mask (a TWS pair's input)
    capture_channels: u32,
    mask: u32,
    /// Told when a headphone's state changes
    events: std::sync::mpsc::Sender<crate::service::ServiceEvent>,
}

#[derive(Default)]
struct State {
    /// Streams set up for further headphones also without one added (the
    /// command line adds them later)
    allowed: bool,
    /// Added, in order; offsets shared with the tap
    wanted: Vec<(Arc<Mutex<OutputStatus>>, Arc<AtomicI32>)>,
    attached: Option<Attached>,
    workers: Vec<Worker>,
}

/// The further headphones (service-wide: they stay added across streams)
#[derive(Clone, Default)]
pub struct MultiOut(Arc<Mutex<State>>);

impl MultiOut {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Adds a headphone; it connects at once if a stream runs. Err with
    /// the reason when [`MAX_OUTPUTS`] are added already.
    /// `tws`: as a TWS pair with the stream's own headphones (one pair at
    /// a time: Err "tws" while there is one).
    pub fn add(&self, addr: [u8; 6], name: String, tws: bool) -> Result<(), &'static str> {
        let mut s = self.lock();
        if s.wanted.iter().any(|(st, _)| st.lock().is_ok_and(|st| st.addr == addr)) {
            return Ok(());
        }
        if s.wanted.len() >= MAX_OUTPUTS {
            return Err("full");
        }
        if tws && s.wanted.iter().any(|(st, _)| st.lock().is_ok_and(|st| st.tws.is_some())) {
            return Err("tws");
        }
        let status =
            Arc::new(Mutex::new(OutputStatus { addr, name, tws: tws.then(Pair::default), ..Default::default() }));
        let offset = Arc::new(AtomicI32::new(0));
        tracing::info!(
            "more headphones: one added{} ({} of {MAX_OUTPUTS})",
            if tws { " as a TWS pair with the stream's headphones" } else { "" },
            s.wanted.len() + 1
        );
        s.wanted.push((status.clone(), offset.clone()));
        if tws {
            apply_pair(&status, &offset);
        }
        // Not the stream's own headphones: they play already
        if let Some(a) = s.attached.clone().filter(|a| a.req.device != addr) {
            let w = spawn(a, addr, status, offset);
            s.workers.push(w);
        }
        Ok(())
    }

    /// Removes a headphone; its connection closes
    pub fn remove(&self, addr: [u8; 6]) {
        let worker = {
            let mut s = self.lock();
            let pair_gone =
                s.wanted.iter().any(|(st, _)| st.lock().is_ok_and(|st| st.addr == addr && st.tws.is_some()));
            s.wanted.retain(|(st, _)| st.lock().map_or(true, |st| st.addr != addr));
            // None left, or the pair gone: the stream's headphones play in
            // stereo again
            if (s.wanted.is_empty() || pair_gone) && self.primary_pick() != Pick::Stereo {
                tracing::info!("more headphones: the stream's headphones play stereo again");
                PRIMARY_MAP.set(Pick::Stereo);
            }
            s.workers.iter().position(|w| w.addr == addr).map(|i| s.workers.remove(i))
        };
        tracing::info!("more headphones: one removed");
        if let Some(w) = worker {
            w.halt();
        }
    }

    /// The developer offset of a headphone added, -500 to 500 ms
    pub fn set_offset(&self, addr: [u8; 6], ms: i32) -> bool {
        let ms = ms.clamp(-MAX_OFFSET_MS, MAX_OFFSET_MS);
        let s = self.lock();
        for (st, off) in &s.wanted {
            if let Ok(mut st) = st.lock()
                && st.addr == addr
            {
                if st.tws.is_some() {
                    // A pair's shift is its own (MultiOut::set_pair)
                    return false;
                }
                st.offset_ms = ms;
                off.store(ms * 1000, Ordering::Release);
                return true;
            }
        }
        false
    }

    /// The codec of a headphone added (None: Auto); its stream starts again
    /// with it
    pub fn set_codec(&self, addr: [u8; 6], choice: Option<CodecKind>) -> bool {
        let s = self.lock();
        for (st, _) in &s.wanted {
            if let Ok(mut st) = st.lock()
                && st.addr == addr
            {
                if st.choice != choice {
                    tracing::info!("more headphones: codec {}", choice.map_or("Auto", |k| k.name()));
                }
                st.choice = choice;
                return true;
            }
        }
        false
    }

    /// What a headphone plays of the sound: one added, or else the
    /// stream's own (any other address); followed from the next frames
    /// A TWS pair's two are set with [`MultiOut::set_pair`] instead.
    pub fn set_pick(&self, addr: [u8; 6], pick: Pick) {
        let s = self.lock();
        let paired = s.wanted.iter().any(|(st, _)| st.lock().is_ok_and(|st| st.tws.is_some()));
        for (st, _) in &s.wanted {
            if let Ok(mut st) = st.lock()
                && st.addr == addr
            {
                if st.tws.is_some() {
                    return;
                }
                if st.pick != pick {
                    tracing::info!("more headphones: a headphone plays {}", pick.key());
                }
                st.pick = pick;
                return;
            }
        }
        // Nothing added: the stream's headphones play alone, in stereo
        if paired || s.wanted.is_empty() {
            return;
        }
        if self.primary_pick() != pick {
            tracing::info!("more headphones: the stream's headphones play {}", pick.key());
        }
        PRIMARY_MAP.set(pick);
    }

    /// The TWS pair's settings (each one left as it is where None); false
    /// without a pair
    pub fn set_pair(
        &self,
        swap: Option<bool>,
        mono: Option<bool>,
        shift_us: Option<i32>,
        linked: Option<bool>,
    ) -> bool {
        let s = self.lock();
        for (st, off) in &s.wanted {
            let changed = st.lock().ok().and_then(|mut st| {
                let before = st.tws?;
                let mut p = before;
                p.swap = swap.unwrap_or(p.swap);
                p.mono = mono.unwrap_or(p.mono);
                p.linked = linked.unwrap_or(p.linked);
                p.shift_us = shift_us.map_or(p.shift_us, |v| v.clamp(-MAX_SHIFT_US, MAX_SHIFT_US));
                st.tws = Some(p);
                Some(p != before)
            });
            match changed {
                Some(changed) => {
                    if changed {
                        apply_pair(st, off);
                    }
                    return true;
                }
                None => continue,
            }
        }
        false
    }

    /// A headphone's volume (0..127, AVRCP): one added with its AVRCP up
    /// (a TWS pair's), within the volume limit; false otherwise. The stream's own: stream.set_volume.
    pub fn set_volume(&self, addr: [u8; 6], volume: u8) -> bool {
        let (host, slot) = {
            let s = self.lock();
            let Some(host) = s.attached.as_ref().map(|a| a.host.clone()) else { return false };
            let slot = s.wanted.iter().find_map(|(st, _)| st.lock().ok().filter(|st| st.addr == addr)?.slot);
            (host, slot)
        };
        let Some(slot) = slot else { return false };
        host.output_set_volume(slot, held(volume));
        true
    }

    /// A TWS pair is added
    pub fn has_pair(&self) -> bool {
        self.lock().wanted.iter().any(|(st, _)| st.lock().is_ok_and(|st| st.tws.is_some()))
    }

    /// What the stream's own headphones play of the sound
    pub fn primary_pick(&self) -> Pick {
        // Made of picks, so it is one
        Pick::of(&PRIMARY_MAP.get()).unwrap_or_default()
    }

    /// The headphones added, in order
    pub fn status(&self) -> Vec<OutputStatus> {
        self.lock().wanted.iter().filter_map(|(st, _)| st.lock().ok().map(|s| s.clone())).collect()
    }

    /// A headphone is added (not only allowed)
    pub(crate) fn has_outputs(&self) -> bool {
        !self.lock().wanted.is_empty()
    }

    /// Streams are set up for further headphones: one is added, or
    /// [`MultiOut::allow`] said so
    pub fn allowed(&self) -> bool {
        let s = self.lock();
        s.allowed || !s.wanted.is_empty()
    }

    /// Streams are set up for further headphones from now on, also before
    /// one is added (the command line's --also-at)
    pub fn allow(&self) {
        self.lock().allowed = true;
    }

    /// A stream to `primary` started on `host`: the headphones added connect
    /// beside it (not `primary` itself) until the guard is dropped
    pub(crate) fn attach(
        &self,
        host: Arc<dyn Host>,
        req: &StreamRequest,
        codec: CodecKind,
        format: Format,
        mask: u32,
        events: std::sync::mpsc::Sender<crate::service::ServiceEvent>,
    ) -> AttachGuard {
        let channels = u32::from(format.channels).min(2);
        let attached = Attached {
            host: host.clone(),
            req: req.clone(),
            codec,
            rate: format.sample_rate,
            channels,
            capture_channels: u32::from(format.channels).max(1),
            mask,
            events,
        };
        let mut s = self.lock();
        let primary = req.device;
        {
            let mut tap = tap();
            *tap = Some(FanOut::new(host.stats().clone()));
        }
        let pending: Vec<_> = s
            .wanted
            .iter()
            .filter_map(|(st, off)| {
                let addr = st.lock().ok()?.addr;
                (addr != primary).then(|| (addr, st.clone(), off.clone()))
            })
            .collect();
        if !pending.is_empty() {
            tracing::info!("more headphones: {} connecting beside the stream", pending.len());
        }
        for (addr, st, off) in pending {
            s.workers.push(spawn(attached.clone(), addr, st, off));
        }
        s.attached = Some(attached);
        AttachGuard(self.clone())
    }

    fn detach(&self) {
        let workers = {
            let mut s = self.lock();
            s.attached = None;
            std::mem::take(&mut s.workers)
        };
        for w in workers {
            w.halt();
        }
        let stopped = tap().take();
        drop(stopped);
        for (st, _) in &self.lock().wanted {
            if let Ok(mut st) = st.lock() {
                st.phase = OutputPhase::Waiting;
                st.codec = None;
                st.added_ms = 0;
            }
        }
    }
}

/// Ends the further headphones' streams when the stream ends
pub struct AttachGuard(MultiOut);

impl Drop for AttachGuard {
    fn drop(&mut self) {
        self.0.detach();
    }
}

/// A TWS pair's settings at work: what each one plays, the shift
fn apply_pair(status: &Mutex<OutputStatus>, offset: &AtomicI32) {
    let Ok(mut st) = status.lock() else { return };
    let Some(pair) = st.tws else { return };
    let (primary, added) = pair.picks();
    st.pick = added;
    PRIMARY_MAP.set(pair.outputs()[0]);
    offset.store(pair.offset_us(), Ordering::Release);
    st.offset_ms = pair.offset_us() / 1000;
    tracing::info!(
        "more headphones: TWS pair: the stream's headphones {}, the other {}, shift {} us",
        primary.key(),
        added.key(),
        pair.shift_us
    );
}

fn spawn(a: Attached, addr: [u8; 6], status: Arc<Mutex<OutputStatus>>, offset: Arc<AtomicI32>) -> Worker {
    let stop = Arc::new(AtomicBool::new(false));
    let thread = {
        let stop = stop.clone();
        pipeline::path_thread::builder("more-headphones")
            .spawn(move || run(&a, addr, &status, &offset, &stop))
            .map_err(|e| tracing::error!("more headphones: the thread did not start: {e}"))
            .ok()
    };
    Worker { addr, stop, thread }
}

/// Changes a headphone's state; the UI is told when it changed
fn set_phase(a: &Attached, status: &Mutex<OutputStatus>, f: impl FnOnce(&mut OutputStatus)) {
    let changed = status.lock().is_ok_and(|mut s| {
        let before = s.clone();
        f(&mut s);
        *s != before
    });
    if changed {
        let _ = a.events.send(crate::service::ServiceEvent::Outputs);
    }
}

/// One further headphone: connect, set up, play until it goes away or is
/// removed, and again
fn run(a: &Attached, addr: [u8; 6], status: &Mutex<OutputStatus>, offset: &Arc<AtomicI32>, stop: &AtomicBool) {
    let stopped = || stop.load(Ordering::Acquire);
    let pause = |d: Duration| {
        let until = Instant::now() + d;
        while Instant::now() < until && !stopped() {
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let mut failures = 0u32;
    // Auto's budget: lowered once for good when the headphone keeps
    // dropping, back to Modest only with another codec chosen
    let mut budget = (Budget::Modest, None);
    while !stopped() {
        set_phase(a, status, |s| s.phase = OutputPhase::Connecting);
        // A TWS pair's second, classic surround's rear: its AVRCP kept
        // (volume, buttons)
        let control = status.lock().is_ok_and(|s| s.tws.is_some() || classic_rear(s.addr));
        let out = match a.host.output_connect(addr, control) {
            Ok(o) => o,
            Err(f) => {
                if failures == 0 {
                    tracing::warn!("more headphones: a headphone did not connect ({f:?}), trying again");
                }
                failures += 1;
                set_phase(a, status, |s| s.phase = OutputPhase::Missing);
                pause(RETRY);
                continue;
            }
        };
        let slot = out.slot;
        let played = play(a, out, status, offset, stop, &mut budget);
        a.host.output_close(slot);
        let restart = matches!(played, Ok(End::Restart));
        set_phase(a, status, |s| {
            s.phase = if restart { OutputPhase::Connecting } else { OutputPhase::Missing };
            s.codec = None;
            s.added_ms = 0;
            s.volume = None;
            s.slot = None;
        });
        match played {
            Ok(_) => failures = 0,
            Err(e) => {
                failures += 1;
                tracing::warn!("more headphones: output {}: {e}", slot + 1);
            }
        }
        if stopped() {
            break;
        }
        if restart {
            tracing::info!("more headphones: output {} connecting again for its codec", slot + 1);
            pause(RESTART_PAUSE);
        } else {
            tracing::info!("more headphones: output {} went away, looking for it again", slot + 1);
            pause(RETRY);
        }
    }
    if let Ok(mut s) = status.lock() {
        s.phase = OutputPhase::Waiting;
    }
}

/// The two volumes of a TWS pair as last seen
#[derive(Default)]
struct Seen {
    primary: Option<u8>,
    added: Option<u8>,
}

/// A TWS pair's volumes: the second's shown; while linked, one that changed
/// (here, on the device or by Windows) sets the other
fn follow_volumes(
    a: &Attached,
    slot: usize,
    status: &Mutex<OutputStatus>,
    link: &bt_api::outputs::OutputLink,
    seen: &mut Seen,
) {
    let added = link.volume.filter(|_| link.avrcp);
    let primary = a.host.remote_volume();
    let linked = status.lock().is_ok_and(|s| s.tws.is_some_and(|p| p.linked));
    set_phase(a, status, |s| s.volume = added);
    // Above the limit each is on its way down to it: no change to follow
    let (primary, added) = (primary.map(held), added.map(held));
    if linked && let (Some(p), Some(v)) = (primary, added) {
        if seen.added.is_some_and(|was| was != v) && v != p {
            tracing::info!("more headphones: TWS pair: the second's volume {v}, the stream's follows");
            a.host.request_volume(v);
        } else if seen.primary.is_some_and(|was| was != p) && v != p {
            tracing::info!("more headphones: TWS pair: the stream's volume {p}, the second follows");
            a.host.output_set_volume(slot, p);
        } else if seen.added.is_none() && v != p {
            // Just joined: the second takes the stream's
            a.host.output_set_volume(slot, p);
        }
    }
    *seen = Seen { primary, added };
}

/// The codec a headphone is to play: a TWS pair's the stream's
/// (`primary`), else the one chosen (None: Auto)
fn wanted_codec(s: &OutputStatus, primary: CodecKind) -> Option<CodecKind> {
    if s.tws.is_some() { Some(primary) } else { s.choice }
}

/// How a connection ended
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    /// The headphones went away, or the worker stops
    Gone,
    /// Another codec: connect again at once
    Restart,
}

/// Sets up and plays one connection until it ends, the worker stops, or
/// its codec is to change (another one chosen, or Auto stepping down)
fn play(
    a: &Attached,
    out: bt_api::outputs::OutputStream,
    status: &Mutex<OutputStatus>,
    offset: &Arc<AtomicI32>,
    stop: &AtomicBool,
    budget: &mut (Budget, Option<CodecKind>),
) -> Result<End, String> {
    let slot = out.slot;
    let n = slot + 1;
    let listed = crate::a2dp_stack::remote_caps(&out.caps);
    let codecs: Vec<CodecKind> = CodecKind::ALL
        .into_iter()
        .filter(|&k| {
            codec::descriptor(k).is_some_and(|c| listed.has(k) && (a.req.developer_codecs || !c.developer_only()))
        })
        .collect();
    let mut choice = None;
    set_phase(a, status, |s| {
        s.codecs = codecs.clone();
        choice = wanted_codec(s, a.codec);
    });
    if choice.is_some_and(|k| !codecs.contains(&k)) && status.lock().is_ok_and(|s| s.tws.is_some()) {
        tracing::warn!("more headphones: output {n} (TWS pair) does not list {}: Auto", a.codec.name());
    }
    if budget.1 != choice {
        *budget = (Budget::Modest, choice);
    }
    let pick = ExtraPick { choice, primary: Some(a.codec), budget: budget.0 };
    let (config, mut enc, auto_budget) =
        crate::stream::extra_codec(&*a.host, &a.req, &listed, a.rate, a.channels, pick)?;
    let kind = config.kind;
    let mtu = a
        .host
        .output_configure(slot, &crate::a2dp_stack::set_configuration(&config))
        .map_err(|e| format!("{} not configured: {e:?}", kind.name()))?;
    enc.mtu = mtu;
    let encoder = codec::create(kind, &enc).map_err(|e| format!("{} encoder: {e}", kind.name()))?;
    let bitrate = encoder.bitrate_kbps();
    if !a.host.output_start(slot) {
        return Err(format!("{} did not start", kind.name()));
    }
    let abr = encoder.abr_active() || encoder.queue_guard_active();
    // Stale audio dropped from its queue as from the stream's
    crate::stream::set_queue_max_wait(&out.stats, kind, &enc.peer);
    let rate = enc.sample_rate;
    let channels = enc.channels;
    let picked = MapHandle::default();
    let mut pick_now = status.lock().map_or(Pick::Stereo, |s| s.pick);
    // A TWS pair plays as one device: the stream's EQ, crossfeed, Swap L/R
    // and mute for both (followed while it plays)
    let paired = status.lock().is_ok_and(|s| s.tws.is_some());
    // Classic surround's rear here: as a pair's second, the mixer's rear
    // lanes in stereo
    let rear = status.lock().is_ok_and(|s| classic_rear(s.addr));
    if rear {
        pick_now = Pick::Stereo;
    }
    let paired = paired || rear;
    // Silent at its own volume 0, as the stream's at theirs (issue #86)
    // and until its volume is known to be within the limit
    let mut start = StartHold::start();
    let zero = Arc::new(AtomicBool::new(start.silent(None)));
    let mut limit = Guard::default();
    let mute: Option<Box<dyn Fn() -> bool + Send>> = paired.then(|| {
        let zero = zero.clone();
        Box::new(move || zero.load(Ordering::Relaxed) || crate::mute_output::key_silenced())
            as Box<dyn Fn() -> bool + Send>
    });
    // A pair's second gets the whole capture and the stream's matrix
    let input_channels = if paired { a.capture_channels } else { channels };
    let mix = if paired { crate::matrix_mix::a2dp_mix(&crate::paths::config_dir()).map(|(h, _)| h) } else { None };
    let mix = if rear { mix.map(|h| h.with_part(pipeline::mix::StereoPart::PairRear)) } else { mix };
    if paired {
        tracing::info!(
            "more headphones: output {n} ({}): {input_channels} capture channel(s), matrix {}",
            if rear { "classic surround's rear" } else { "TWS pair" },
            if mix.is_some() { "on" } else { "off" }
        );
    }
    picked.set(pick_now);
    let (pipeline, input) = Pipeline::start(
        PipelineConfig {
            encoder,
            input: InputFormat { sample_rate: rate, channels: input_channels as u16, sample: SampleType::F32 },
            channels,
            mtu,
            abr,
            buffer: BufferPreset::Standard,
            hold: false,
            mute,
            media_eq: paired.then(crate::media_eq::handle),
            crossfeed: paired.then(crate::crossfeed::handle),
            swap: paired.then(crate::le_channels::handle),
            map: Some(picked.clone()),
            mix,
            channel_mask: if paired { a.mask } else { 0 },
            balance: None,
            gain: None,
            volume_ramp: None,
        },
        out.media,
        out.stats.clone(),
    );
    let codec = format!("{}, {} kHz", kind.name(), f64::from(rate) / 1000.0);
    tracing::info!(
        "more headphones: output {n} plays {codec}, {bitrate} kbps, {} capture -> {rate} Hz, ABR {abr}",
        if rate == a.rate { "same rate as the" } else { "resampled from the" }
    );
    tap_add(Output::new(slot, input, a.rate, rate, input_channels as usize, out.stats.clone(), offset.clone()));
    set_phase(a, status, |s| {
        s.slot = Some(slot);
        s.phase = OutputPhase::Playing;
        s.codec = Some(codec.clone());
        s.bitrate_kbps = bitrate;
    });
    let mut seen = Seen::default();
    // Packets made but none sent for a while: the connection is stuck (seen
    // after the stream's headphones' voice link): connect again
    let mut stuck = (out.stats.packets_sent.load(Ordering::Relaxed), out.stats.dropped(), Instant::now());
    let mut last_log = Instant::now();
    let mut watch = DropWatch::new(out.stats.packets_sent.load(Ordering::Relaxed), out.stats.dropped());
    let mut end = End::Gone;
    while !stop.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(100));
        let link = a.host.output_link(slot);
        if !link.connected || !link.streaming {
            break;
        }
        let volume = link.volume.filter(|_| link.avrcp);
        zero.store(link.volume == Some(0) || start.silent(volume), Ordering::Relaxed);
        if let Some(to) = limit.check(volume) {
            a.host.output_set_volume(slot, to);
        }
        let (sent, dropped) = (out.stats.packets_sent.load(Ordering::Relaxed), out.stats.dropped());
        if sent != stuck.0 || dropped == stuck.1 {
            stuck = (sent, dropped, Instant::now());
        } else if stuck.2.elapsed() >= STUCK {
            tracing::warn!("more headphones: output {n} sends nothing while its audio is dropped: connecting again");
            end = End::Restart;
            break;
        }
        // Its volume known; a pair's second follows the stream's (the
        // rear, no pair, keeps its own)
        if paired {
            follow_volumes(a, slot, status, &link, &mut seen);
        }
        if let Ok(p) = status.lock().map(|s| s.pick)
            && !rear
            && p != pick_now
        {
            pick_now = p;
            picked.set(p);
        }
        if status.lock().is_ok_and(|s| wanted_codec(&s, a.codec) != choice) {
            tracing::info!("more headphones: output {n}: another codec chosen");
            end = End::Restart;
            break;
        }
        let added = tap_added(slot);
        let live = out.stats.live_codec().map(|l| l.bitrate_kbps);
        set_phase(a, status, |s| {
            s.reported_ms = out.stats.sink_delay().map(|d| d.as_millis() as u32);
            s.added_ms = added;
            if let Some(k) = live {
                s.bitrate_kbps = k;
            }
        });
        if last_log.elapsed() >= WATCH_WINDOW {
            last_log = Instant::now();
            tracing::info!("more headphones: output {n}: {}", totals(&out.stats, added));
            let dropping = watch.window(out.stats.packets_sent.load(Ordering::Relaxed), out.stats.dropped());
            // Auto steps down once; a codec chosen stays
            if dropping && auto_budget == Some(Budget::Modest) {
                tracing::warn!(
                    "more headphones: output {n} keeps dropping packets, Auto steps down to a lower bit rate"
                );
                budget.0 = Budget::Low;
                end = End::Restart;
                break;
            }
        }
    }
    let added = tap_added(slot);
    tap_remove(slot);
    pipeline.stop();
    tracing::info!("more headphones: output {n} totals: codec {codec}, {}", totals(&out.stats, added));
    Ok(end)
}

fn totals(stats: &LinkStats, added: u32) -> String {
    format!(
        "{} packets sent, {} dropped, delay report {}, {added} ms added",
        stats.packets_sent.load(Ordering::Relaxed),
        stats.dropped(),
        stats.sink_delay().map_or("none".into(), |d| format!("{} ms", d.as_millis()))
    )
}

// ---------------------------------------------------------------------------
// The stream's capture, for every headphone
// ---------------------------------------------------------------------------

/// The fan-out of the stream running (None: no stream, or not set up for
/// further headphones)
static TAP: Mutex<Option<FanOut>> = Mutex::new(None);

fn tap() -> MutexGuard<'static, Option<FanOut>> {
    TAP.lock().unwrap_or_else(|e| e.into_inner())
}

fn tap_add(out: Output) {
    if let Some(t) = tap().as_mut() {
        t.add(out);
    }
}

fn tap_remove(slot: usize) {
    // Dropped with the lock given back
    let removed = tap().as_mut().and_then(|t| t.remove(slot));
    drop(removed);
}

/// How much later a headphone gets the audio now (ms)
fn tap_added(slot: usize) -> u32 {
    tap().as_ref().map_or(0, |t| t.added_ms(slot))
}

/// The stream's capture for its own encoder while further headphones are
/// added (`input`): delayed when one of them plays later. False when there
/// is nothing to do here (the caller pushes as always).
pub(crate) fn primary_audio(input: &mut CaptureInput, data: &[u8], silence: usize, format: Format) -> bool {
    tap().as_mut().is_some_and(|t| t.primary(input, data, silence, crate::stream::input_format(format)))
}

/// The stream's capture: audio for the further headphones too
pub(crate) fn tap_audio(data: &[u8], silence: usize, format: Format) {
    if let Some(t) = tap().as_mut() {
        t.feed(data, silence, crate::stream::input_format(format));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tws_pair_plays_left_and_right_swapped_mono_and_shifted() {
        let m = MultiOut::default();
        let (one, two) = ([0, 0, 0, 0, 0, 1], [0, 0, 0, 0, 0, 2]);
        // Nothing added: the stream's headphones stay stereo
        m.set_pick([9; 6], Pick::Left);
        assert_eq!(m.primary_pick(), Pick::Stereo);
        m.add(one, "One".into(), true).unwrap();
        assert_eq!(m.add(two, "Two".into(), true), Err("tws"));
        assert_eq!((m.primary_pick(), m.status()[0].pick), (Pick::Left, Pick::Right));
        // Its channels are the pair's, not set one by one
        m.set_pick(one, Pick::Mono);
        m.set_pick([9; 6], Pick::Mono);
        assert_eq!((m.primary_pick(), m.status()[0].pick), (Pick::Left, Pick::Right));
        assert!(m.set_pair(Some(true), None, Some(2_500), None));
        assert_eq!((m.primary_pick(), m.status()[0].pick), (Pick::Right, Pick::Left));
        // Swapped: the one added is the left one, later
        let offset = |m: &MultiOut| m.lock().wanted[0].1.load(Ordering::Acquire);
        assert_eq!(offset(&m), 2_500);
        assert!(m.set_pair(Some(false), Some(true), Some(500_000), Some(false)));
        assert_eq!((m.primary_pick(), m.status()[0].pick), (Pick::Mono, Pick::Mono));
        assert_eq!(offset(&m), -MAX_SHIFT_US);
        // A shift is not an offset of its own
        assert!(!m.set_offset(one, 20));
        // Its codec is the stream's
        assert_eq!(wanted_codec(&m.status()[0], CodecKind::Aac), Some(CodecKind::Aac));
        m.add(two, "Two".into(), false).unwrap();
        m.remove(one);
        assert_eq!(m.primary_pick(), Pick::Stereo);
        assert!(!m.set_pair(Some(true), None, None, None));
        m.remove(two);
    }
}
