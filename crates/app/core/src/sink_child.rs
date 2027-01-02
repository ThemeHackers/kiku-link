//! The A2DP sink tool on an adapter of its own (developer mode): receiving
//! and sending then use two radios. BTstack runs one controller per process
//! (btstack-sys allows one stack), so the second adapter gets a process of
//! its own: `bluecaster-core.exe --sink-host`, started and ended by the core
//! with the tool. What it shares with other such processes is in
//! [`crate::stack_child`].
//!
//! The child runs only the stack and the tool's stack side
//! ([`bt_host::sink`]); the media packets go to the core as they arrived and
//! the core decodes and plays them as for the tool on its own stack
//! ([`crate::sink`]). Rendering therefore stays where it is: in the core, or
//! through its session agent in service mode.
//!
//! The two talk over the child's standard handles, private to the pair:
//! - stdout: frames of a kind byte, a u32 LE length and the payload: Ready
//!   (JSON, once: the tool is on, or why the adapter did not open), State
//!   (JSON, on a change and twice a second, with the radio readings of the
//!   source's link) and Media (u32 LE configuration generation, then the
//!   packet);
//! - stdin: the line `stop`; its end (the core exited or crashed) stops the
//!   child too;
//! - stderr: the child's log lines, which the core writes into its own log.
//!
//! The child's pairing data (link keys) is kept apart from the core's:
//! `<config>\sink-adapter\pairing\`. A phone pairs with the second adapter's
//! own address.

use std::io::{self, BufRead, Read, Write};
use std::process::{Child, ChildStdin};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bt_api::{SinkConfig, SinkPacket, SinkRadio, SinkSetup, SinkShared, SinkState};
use serde::{Deserialize, Serialize};

use crate::messages::Msg;
use crate::stack_child::{
    self, ChildArgs, ChildKind, NotReady, ReadyReport, Started, UNAVAILABLE, parse_args, ready_channel, ready_message,
};

/// The child's first argument
pub const CHILD_ARG: &str = "--sink-host";
/// The tool's process among the core's children
pub(crate) const CHILD: ChildKind = ChildKind {
    arg: CHILD_ARG,
    tag: "sink",
    folder: "sink-adapter",
    name: "A2DP sink",
    log_prefix: "sink adapter",
    log_thread: "sink-child-log",
    host_name: "sink host",
    info: |m| tracing::info!("{m}"),
    warn: |m| tracing::warn!("{m}"),
};
/// After `stop`: the child turns the tool off and shuts its stack down
const EXIT_WAIT: Duration = Duration::from_secs(5);
/// The child reports its state this often (and on every change)
const STATE_EVERY: Duration = Duration::from_millis(500);
/// Larger than any frame the child sends
const MAX_FRAME: usize = 1 << 20;
/// Media packets waiting for the pipe in the child
const QUEUE_PACKETS: usize = 512;

const FRAME_READY: u8 = 1;
const FRAME_STATE: u8 = 2;
const FRAME_MEDIA: u8 = 3;

/// What the core starts the child with
#[derive(Debug, Clone)]
pub struct ChildSpec {
    pub child: stack_child::ChildSpec,
    /// The codecs offered to a source (`--codecs`)
    pub codecs: Vec<codec::CodecKind>,
}

/// Ready: None when the tool is on, else the message key of why not
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Ready {
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    args: Vec<String>,
}

/// [`SinkState`] on the pipe, with the source's name
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct WireState {
    on: bool,
    visible: bool,
    remote: Option<[u8; 6]>,
    config: Option<WireConfig>,
    streaming: bool,
    volume: Option<u8>,
    generation: u32,
    remote_name: Option<String>,
    /// The source's link (absent from a child before it)
    #[serde(default)]
    radio: WireRadio,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct WireRadio {
    rssi: Option<i8>,
    afh_in_use: Option<u32>,
    afh_map: Option<[u8; 10]>,
    /// LMP features page 0
    features: Option<[u8; 8]>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct WireConfig {
    /// CodecKind::key
    codec: String,
    /// The codec information the source set
    info: Vec<u8>,
}

impl WireState {
    fn new(s: &SinkState, remote_name: Option<String>) -> WireState {
        WireState {
            on: s.on,
            visible: s.visible,
            remote: s.remote,
            config: s.config.as_ref().map(|c| WireConfig {
                codec: crate::a2dp_stack::kind_of(c.tag).map_or("", |k| k.key()).to_string(),
                info: c.info.clone(),
            }),
            streaming: s.streaming,
            volume: s.volume,
            generation: s.generation,
            remote_name,
            radio: WireRadio {
                rssi: s.radio.rssi,
                afh_in_use: s.radio.afh_in_use,
                afh_map: s.radio.afh_map,
                features: s.radio.features.map(|f| f.0),
            },
        }
    }

    fn state(&self) -> SinkState {
        SinkState {
            on: self.on,
            visible: self.visible,
            remote: self.remote,
            config: self.config.as_ref().and_then(|c| {
                let kind = codec::CodecKind::ALL.into_iter().find(|k| k.key() == c.codec)?;
                Some(SinkConfig { tag: crate::a2dp_stack::tag(kind), info: c.info.clone() })
            }),
            streaming: self.streaming,
            volume: self.volume,
            generation: self.generation,
            radio: SinkRadio {
                rssi: self.radio.rssi,
                afh_in_use: self.radio.afh_in_use,
                afh_map: self.radio.afh_map,
                features: self.radio.features.map(media_queue::stats::RemoteFeatures),
            },
        }
    }
}

fn write_frame(w: &mut impl Write, kind: u8, payload: &[u8]) -> io::Result<()> {
    let mut head = [0u8; 5];
    head[0] = kind;
    head[1..].copy_from_slice(&(payload.len() as u32).to_le_bytes());
    w.write_all(&head)?;
    w.write_all(payload)?;
    w.flush()
}

/// The next frame; None at the end of the pipe
fn read_frame(r: &mut impl Read) -> io::Result<Option<(u8, Vec<u8>)>> {
    let mut head = [0u8; 5];
    match r.read_exact(&mut head) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let len = u32::from_le_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if len > MAX_FRAME {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("a frame of {len} bytes")));
    }
    let mut payload = vec![0u8; len];
    r.read_exact(&mut payload)?;
    Ok(Some((head[0], payload)))
}

// ---- The core's side ---------------------------------------------------

/// The child process while the tool runs on it
pub struct SinkChild {
    process: Mutex<Child>,
    stdin: Mutex<Option<ChildStdin>>,
    /// The source's name, as the child learned it
    name: Arc<Mutex<Option<String>>>,
    pid: u32,
    /// stop() or kill() saw it end
    ended: AtomicBool,
}

impl SinkChild {
    /// Starts the child and waits until its stack is up and the tool on. Its
    /// state goes to `shared`, its media packets to `media`; `changed` is
    /// called on every new state and once the child ended. Err: why the
    /// adapter did not open (a message for the UI).
    pub fn start(
        spec: &ChildSpec,
        shared: Arc<SinkShared>,
        media: SyncSender<SinkPacket>,
        changed: Box<dyn Fn() + Send>,
    ) -> Result<SinkChild, Msg> {
        let cmd = CHILD.command(&spec.child, &own_options(&spec.codecs))?;
        let Started { process, stdin, stdout } = CHILD.spawn(cmd)?;
        let pid = process.id();
        let name = Arc::new(Mutex::new(None));
        let (ready, ready_rx) = ready_channel();
        let reader = Reader { shared, media, name: name.clone(), ready, changed };
        let spawned =
            stdout.map(|out| std::thread::Builder::new().name("sink-child".into()).spawn(move || reader.run(out)));
        let me = SinkChild {
            process: Mutex::new(process),
            stdin: Mutex::new(stdin),
            name,
            pid,
            ended: AtomicBool::new(false),
        };
        if !matches!(spawned, Some(Ok(_))) {
            me.kill();
            return Err(Msg::new(UNAVAILABLE));
        }
        match CHILD.wait_ready(&ready_rx) {
            Ok(()) => Ok(me),
            Err(NotReady::Refused(msg)) => {
                me.stop();
                Err(msg)
            }
            Err(NotReady::NoAnswer) => {
                me.kill();
                Err(Msg::new(UNAVAILABLE))
            }
        }
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// The source's name, once the child learned it
    pub fn remote_name(&self) -> Option<String> {
        self.name.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The child still runs
    pub fn running(&self) -> bool {
        stack_child::running(&mut self.process.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Ends the child: `stop`, then the end of its input; ended by force if
    /// it did not exit in time. Nothing when it ended already.
    pub fn stop(&self) {
        if let Some(mut stdin) = self.stdin.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = stdin.write_all(b"stop\n").and_then(|_| stdin.flush());
        }
        let deadline = Instant::now() + EXIT_WAIT;
        let mut process = self.process.lock().unwrap_or_else(|e| e.into_inner());
        if self.ended.swap(true, Ordering::AcqRel) {
            return;
        }
        while !CHILD.gone(&mut process, deadline) {
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn kill(&self) {
        self.stdin.lock().unwrap_or_else(|e| e.into_inner()).take();
        self.ended.store(true, Ordering::Release);
        stack_child::end_by_force(&mut self.process.lock().unwrap_or_else(|e| e.into_inner()));
    }
}

impl Drop for SinkChild {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The child's stdout on the core's side
struct Reader {
    shared: Arc<SinkShared>,
    media: SyncSender<SinkPacket>,
    name: Arc<Mutex<Option<String>>>,
    ready: ReadyReport,
    changed: Box<dyn Fn() + Send>,
}

impl Reader {
    fn run(mut self, out: impl Read) {
        let mut out = io::BufReader::with_capacity(64 * 1024, out);
        let mut dropped = 0u64;
        loop {
            let frame = match read_frame(&mut out) {
                Ok(Some(f)) => f,
                Ok(None) => break,
                Err(e) => {
                    tracing::warn!("A2DP sink: the second adapter's process sent no valid frame: {e}");
                    break;
                }
            };
            match frame {
                (FRAME_READY, payload) => {
                    let msg = match serde_json::from_slice::<Ready>(&payload) {
                        Ok(Ready { error, args }) => ready_message(error, args),
                        Err(_) => Some(Msg::new(UNAVAILABLE)),
                    };
                    self.ready.tell(msg);
                }
                (FRAME_STATE, payload) => {
                    if let Ok(w) = serde_json::from_slice::<WireState>(&payload) {
                        *self.name.lock().unwrap_or_else(|e| e.into_inner()) = w.remote_name.clone();
                        self.shared.set(w.state());
                        (self.changed)();
                    }
                }
                (FRAME_MEDIA, payload) if payload.len() >= 4 => {
                    let generation = u32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]]);
                    // The counts of the tool's own stack, as on it
                    self.shared.packets.fetch_add(1, Ordering::Relaxed);
                    self.shared.bytes.fetch_add(payload.len() as u64 - 4, Ordering::Relaxed);
                    let packet = SinkPacket { generation, data: payload[4..].to_vec() };
                    match self.media.try_send(packet) {
                        Ok(()) => {}
                        Err(TrySendError::Full(_)) => {
                            dropped += 1;
                            if dropped.is_power_of_two() {
                                tracing::warn!(
                                    "A2DP sink: {dropped} packet(s) of the second adapter dropped, the decoder is behind"
                                );
                            }
                        }
                        Err(TrySendError::Disconnected(_)) => {}
                    }
                }
                _ => {}
            }
        }
        CHILD.output_ended(&mut self.ready);
        let Reader { shared, media, changed, .. } = self;
        shared.set(SinkState { generation: shared.state().generation, ..Default::default() });
        // The decoder sees the end of its queue: the tool is off
        drop(media);
        changed();
    }
}

// ---- The child ---------------------------------------------------------

/// The options only this child has
fn own_options(codecs: &[codec::CodecKind]) -> [(&'static str, String); 1] {
    [("--codecs", codec_keys(codecs))]
}

/// Codec keys as the child takes them: "sbc,aac"
fn codec_keys(codecs: &[codec::CodecKind]) -> String {
    codecs.iter().map(|k| k.key()).collect::<Vec<_>>().join(",")
}

#[derive(Debug, PartialEq)]
struct SinkArgs {
    child: ChildArgs,
    /// Absent: the default ones
    codecs: Vec<codec::CodecKind>,
}

fn parse_child(args: &[String]) -> Result<SinkArgs, String> {
    let mut codecs = codec::caps::sink_default_codecs();
    let child = parse_args(args, |option, it| {
        if option != "--codecs" {
            return Ok(false);
        }
        let keys: Vec<&str> = it.next().map(|v| v.split(',').collect()).unwrap_or_default();
        codecs = codec::caps::sink_codecs_from_keys(&keys).map_err(|k| format!("unknown codec {k}"))?;
        Ok(true)
    })?;
    Ok(SinkArgs { child, codecs })
}

/// The child's frames to the core (stdout); false once the core is gone
struct Frames<W: Write>(W);

impl<W: Write> Frames<W> {
    fn send(&mut self, kind: u8, payload: &[u8]) -> bool {
        write_frame(&mut self.0, kind, payload).is_ok()
    }

    fn ready(&mut self, error: Option<&Msg>) -> bool {
        let r =
            Ready { error: error.map(|m| m.key.to_string()), args: error.map(|m| m.args.clone()).unwrap_or_default() };
        self.send(FRAME_READY, &serde_json::to_vec(&r).unwrap_or_default())
    }
}

/// `bluecaster-core.exe --sink-host`: the A2DP sink tool on the adapter
/// named, until the core says stop or goes away. Logs to stderr (set up by
/// the caller). Exit code 0, or 1 when the adapter did not open, 2 for bad
/// arguments.
pub fn run_child(args: &[String]) -> i32 {
    let opts = match parse_child(args) {
        Ok(o) => o,
        Err(e) => {
            tracing::error!("sink host: {e}");
            return 2;
        }
    };
    CHILD.set_up_process(&opts.child);
    let mut frames = Frames(io::stdout().lock());
    let host = match CHILD.start_stack(&opts.child, |_, _| {}) {
        Ok(h) => h,
        Err(m) => {
            frames.ready(Some(&m));
            return 1;
        }
    };
    let (tx, rx) = mpsc::sync_channel(QUEUE_PACKETS);
    let setup =
        SinkSetup { media: tx, visible: crate::sink::VISIBLE, listed: crate::a2dp_stack::sink_listed(&opts.codecs) };
    let Some(shared) = host.sink_enable(setup) else {
        tracing::warn!("A2DP sink: the stack did not answer");
        frames.ready(Some(&Msg::new("error.btstack_init")));
        host.shutdown();
        return 1;
    };
    if !frames.ready(None) {
        host.shutdown();
        return 0;
    }
    // `stop`, or the end of the core's pipe (the core exited or crashed)
    let stop = Arc::new(AtomicBool::new(false));
    {
        let stop = stop.clone();
        let _ = std::thread::Builder::new().name("sink-host-stdin".into()).spawn(move || {
            for line in io::stdin().lock().lines() {
                match line {
                    Ok(l) if l.trim() == "stop" => break,
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
            stop.store(true, Ordering::Release);
        });
    }
    // The stack's notices of a changed state
    let changed = Arc::new(AtomicBool::new(true));
    if let Some(events) = host.take_events() {
        let changed = changed.clone();
        let _ = std::thread::Builder::new().name("sink-host-events".into()).spawn(move || {
            while let Ok(e) = events.recv() {
                if matches!(e, bt_api::HostEvent::Sink) {
                    changed.store(true, Ordering::Release);
                }
            }
        });
    }
    let name: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let mut named: Option<[u8; 6]> = None;
    let mut last: Option<WireState> = None;
    let mut next_state = Instant::now();
    let mut media = Vec::new();
    let mut gone = false;
    while !stop.load(Ordering::Acquire) && !gone {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(p) => {
                // The configuration a packet belongs to reaches the core
                // before the packet: its decoder is made from it
                if last.as_ref().is_none_or(|l| l.generation != p.generation) {
                    let wire = WireState::new(&shared.state(), name.lock().unwrap_or_else(|e| e.into_inner()).clone());
                    gone |= !frames.send(FRAME_STATE, &serde_json::to_vec(&wire).unwrap_or_default());
                    last = Some(wire);
                }
                media.clear();
                media.extend_from_slice(&p.generation.to_le_bytes());
                media.extend_from_slice(&p.data);
                gone |= !frames.send(FRAME_MEDIA, &media);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                tracing::warn!("A2DP sink: the stack ended");
                break;
            }
        }
        if changed.swap(false, Ordering::AcqRel) || Instant::now() >= next_state {
            next_state = Instant::now() + STATE_EVERY;
            let state = shared.state();
            // The source's name, once per device, asked on a thread of its
            // own (it may take seconds); never logged
            if state.remote != named {
                named = state.remote;
                *name.lock().unwrap_or_else(|e| e.into_inner()) = None;
                if let Some(addr) = state.remote {
                    let (host, name, changed) = (host.clone(), name.clone(), changed.clone());
                    let _ = std::thread::Builder::new().name("sink-host-name".into()).spawn(move || {
                        let n = host.remote_name(addr);
                        *name.lock().unwrap_or_else(|e| e.into_inner()) = n;
                        changed.store(true, Ordering::Release);
                    });
                }
            }
            let wire = WireState::new(&state, name.lock().unwrap_or_else(|e| e.into_inner()).clone());
            if last.as_ref() != Some(&wire) {
                gone |= !frames.send(FRAME_STATE, &serde_json::to_vec(&wire).unwrap_or_default());
                last = Some(wire);
            }
        }
    }
    tracing::info!("A2DP sink: turning off");
    host.sink_disable();
    host.shutdown();
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stack_child::ChildTransport;

    #[test]
    fn frames_round_trip_and_end_cleanly() {
        let mut buf = Vec::new();
        write_frame(&mut buf, FRAME_MEDIA, &[1, 2, 3]).unwrap();
        write_frame(&mut buf, FRAME_READY, b"{}").unwrap();
        let mut r = io::Cursor::new(buf);
        assert_eq!(read_frame(&mut r).unwrap(), Some((FRAME_MEDIA, vec![1, 2, 3])));
        assert_eq!(read_frame(&mut r).unwrap(), Some((FRAME_READY, b"{}".to_vec())));
        assert_eq!(read_frame(&mut r).unwrap(), None);
        // A length no frame has: the pipe is not the child's
        let mut bad = io::Cursor::new(vec![FRAME_MEDIA, 0xFF, 0xFF, 0xFF, 0x7F]);
        assert!(read_frame(&mut bad).is_err());
    }

    #[test]
    fn the_state_crosses_the_pipe_whole() {
        let s = SinkState {
            on: true,
            visible: false,
            remote: Some([1, 2, 3, 4, 5, 6]),
            config: Some(SinkConfig {
                tag: crate::a2dp_stack::tag(codec::CodecKind::AptxHd),
                info: vec![0xD7, 0, 0, 0],
            }),
            streaming: true,
            volume: Some(64),
            generation: 3,
            radio: SinkRadio {
                rssi: Some(-4),
                afh_in_use: Some(40),
                afh_map: Some([0xFF, 0xFF, 0, 0, 0xFF, 0xFF, 0xFF, 0, 0, 0x7F]),
                features: Some(media_queue::stats::RemoteFeatures([0x03, 0, 0, 0x06, 0x80, 0x01, 0, 0])),
            },
        };
        let w = WireState::new(&s, Some("Phone".into()));
        let back: WireState = serde_json::from_slice(&serde_json::to_vec(&w).unwrap()).unwrap();
        assert_eq!(back.state(), s);
        assert_eq!(back.remote_name.as_deref(), Some("Phone"));
        for kind in codec::CodecKind::ALL {
            let s = SinkState {
                config: Some(SinkConfig { tag: crate::a2dp_stack::tag(kind), info: Vec::new() }),
                ..s.clone()
            };
            assert_eq!(WireState::new(&s, None).state().config.unwrap().tag, crate::a2dp_stack::tag(kind));
        }
    }

    /// The command line the core writes, whole and in order, and what the
    /// child reads back
    #[test]
    fn what_the_core_writes_the_child_reads() {
        let codecs = vec![codec::CodecKind::Sbc, codec::CodecKind::Aac];
        let usb = r"USB\VID_0BDA&PID_8771\1";
        for (transport, option, value) in [
            (ChildTransport::Usb(usb.into()), "--usb", usb),
            (ChildTransport::Tcp("127.0.0.1:9".into()), "--hci-tcp", "127.0.0.1:9"),
        ] {
            for service_scope in [false, true] {
                let spec = stack_child::ChildSpec { transport: transport.clone(), config_dir: "C:/a b".into() };
                let written = CHILD.arguments(&spec, &own_options(&codecs), service_scope);
                let written: Vec<String> = written.into_iter().map(|a| a.into_string().unwrap()).collect();
                let mut expected = vec!["--sink-host", option, value, "--config", "C:/a b", "--codecs", "sbc,aac"];
                if service_scope {
                    expected.push("--service-scope");
                }
                assert_eq!(written, expected);
                let child = ChildArgs { transport: transport.clone(), config: "C:/a b".into(), service_scope };
                assert_eq!(parse_child(&written[1..]), Ok(SinkArgs { child, codecs: codecs.clone() }));
            }
        }
    }

    #[test]
    fn child_arguments() {
        let args = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
        let a = parse_child(&args("--hci-tcp 127.0.0.1:9 --config C:/x --service-scope")).unwrap();
        assert_eq!(a.child.transport, ChildTransport::Tcp("127.0.0.1:9".into()));
        assert_eq!((a.child.config, a.child.service_scope), (std::path::PathBuf::from("C:/x"), true));
        let a = parse_child(&args(r"--usb USB\VID_0BDA&PID_8771\1 --config C:/x")).unwrap();
        assert_eq!(a.child.transport, ChildTransport::Usb(r"USB\VID_0BDA&PID_8771\1".into()));
        assert!(!a.child.service_scope);
        assert_eq!(a.codecs, codec::caps::sink_default_codecs());
        let a = parse_child(&args("--hci-tcp x --config C:/x --codecs aac,opus")).unwrap();
        assert_eq!(a.codecs, vec![codec::CodecKind::Sbc, codec::CodecKind::Aac, codec::CodecKind::Opus]);
        let all = codec::caps::SINK_CODECS.to_vec();
        let a = parse_child(&args(&format!("--hci-tcp x --config C:/x --codecs {}", codec_keys(&all)))).unwrap();
        assert_eq!(a.codecs, all);
        assert!(parse_child(&args("--hci-tcp x --config C:/x --codecs aptxad")).is_err());
        assert!(parse_child(&args("--config C:/x")).is_err());
        assert!(parse_child(&args("--usb x --config C:/x --other")).is_err());
    }

    #[test]
    fn the_reader_ends_the_tool_with_the_pipe() {
        let mut buf = Vec::new();
        write_frame(&mut buf, FRAME_READY, br#"{"error":null}"#).unwrap();
        let state = WireState { on: true, visible: true, generation: 1, ..Default::default() };
        write_frame(&mut buf, FRAME_STATE, &serde_json::to_vec(&state).unwrap()).unwrap();
        let mut media = 1u32.to_le_bytes().to_vec();
        media.extend_from_slice(&[0x80, 0x60]);
        write_frame(&mut buf, FRAME_MEDIA, &media).unwrap();
        let shared = Arc::new(SinkShared::default());
        let (tx, rx) = mpsc::sync_channel(4);
        let (ready, ready_rx) = ready_channel();
        let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let c = count.clone();
        let reader = Reader {
            shared: shared.clone(),
            media: tx,
            name: Arc::new(Mutex::new(None)),
            ready,
            changed: Box::new(move || {
                c.fetch_add(1, Ordering::Relaxed);
            }),
        };
        reader.run(io::Cursor::new(buf));
        assert_eq!(ready_rx.recv().unwrap(), None);
        let p = rx.recv().unwrap();
        assert_eq!((p.generation, p.data), (1, vec![0x80, 0x60]));
        // The pipe ended: the queue too, the state is off, two changes seen
        assert!(rx.recv().is_err());
        assert!(!shared.state().on);
        assert_eq!(shared.state().generation, 1);
        assert_eq!(count.load(Ordering::Relaxed), 2);
        // The media packet counted as the tool's own stack counts it
        assert_eq!(shared.packets.load(Ordering::Relaxed), 1);
        assert_eq!(shared.bytes.load(Ordering::Relaxed), 2);
    }
}
