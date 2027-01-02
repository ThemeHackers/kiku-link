//! The LE Audio unicast sink tool (developer mode): the PC as a Bluetooth LE
//! Audio speaker for a phone or another LE Audio source. The stack side is
//! the BAP sink module of bt-host and of bt-stack-host; here the ISO SDUs it queues are decoded (LC3,
//! pipeline's `le_sink`) and played on a Windows output through a render
//! channel (or written to a WAV file by the CLI / emulator tests).
//!
//! One thread, "le-sink-decode", per run: it takes the stack's events, opens
//! a decoder and render channel at each configuration, decodes each SDU and
//! reports the state and counters to the caller.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use audio_capture::{Format, SampleFormat};
use bt_api::{Host, LeSinkConfig, LeSinkEvent, LeSinkSetup, LeSinkShared};
use pipeline::le_sink::{LeSinkDecoder, SinkConfig, SinkCounters, StreamConfig};
use session_host::host::render::RenderChannel;

use crate::service::ServiceEvent;
use crate::sink::SinkOutput;

/// Events (SDUs and configurations) waiting for the decoder
const QUEUE_EVENTS: usize = 512;
/// A render channel that did not open, or was lost: tried again after this
const REOPEN_EVERY: Duration = Duration::from_secs(1);
/// The GUI is told the state and counters this often (and on a stop)
const REPORT_EVERY: Duration = Duration::from_millis(500);

/// The tool's state and counters at one moment
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LeSinkStatus {
    pub on: bool,
    pub visible: bool,
    pub connected: bool,
    pub streaming: bool,
    /// The connected source (never logged)
    pub remote: Option<[u8; 6]>,
    pub config: Option<LeSinkConfig>,
    /// ISO SDUs received and their bytes
    pub packets: u64,
    pub bytes: u64,
    /// SDUs dropped because the decoder did not keep up
    pub dropped: u64,
    /// Stereo frames decoded
    pub frames: u64,
    pub concealed: u64,
    pub errors: u64,
    /// The output id ("" the default output)
    pub output: String,
}

struct Run {
    host: Arc<dyn Host>,
    shared: Arc<LeSinkShared>,
    output: String,
    stop: Arc<AtomicBool>,
    counters: Arc<Mutex<SinkCounters>>,
    thread: Option<JoinHandle<()>>,
}

impl Run {
    fn ended(&self) -> bool {
        self.thread.as_ref().is_none_or(|t| t.is_finished())
    }
}

/// The tool in the service
#[derive(Default)]
pub struct LeSinkTool {
    run: Mutex<Option<Run>>,
    starting: Mutex<()>,
}

struct Decode {
    rx: Receiver<LeSinkEvent>,
    stop: Arc<AtomicBool>,
    output: SinkOutput,
    counters: Arc<Mutex<SinkCounters>>,
    events: std::sync::mpsc::Sender<ServiceEvent>,
    decoder: Option<LeSinkDecoder>,
    channel: Option<RenderChannel>,
    channel_rate: u32,
    next_open: Instant,
    pcm: Vec<i16>,
    bytes: Vec<u8>,
    next_report: Instant,
}

impl Decode {
    fn run(mut self) {
        loop {
            if self.stop.load(Ordering::Acquire) {
                break;
            }
            match self.rx.recv_timeout(Duration::from_millis(50)) {
                Ok(ev) => self.on_event(ev),
                Err(RecvTimeoutError::Timeout) => {}
                // The stack ended (the tool was turned off, or the stack stopped)
                Err(RecvTimeoutError::Disconnected) => break,
            }
            if Instant::now() >= self.next_report {
                self.next_report = Instant::now() + REPORT_EVERY;
                let _ = self.events.send(ServiceEvent::Sink);
            }
        }
        if let Some(ch) = self.channel.take() {
            ch.close(Duration::from_secs(2));
        }
        tracing::info!("LE Audio sink: decoding ended");
        let _ = self.events.send(ServiceEvent::Sink);
    }

    fn open_channel(&mut self, rate: u32) -> Option<RenderChannel> {
        let f = Format { sample_rate: rate, channels: 2, sample_format: SampleFormat::I16 };
        let target = self.output.target();
        match session_host::host::render::open_render(f, target) {
            Ok(ch) => Some(ch),
            Err(e) => {
                tracing::warn!("LE Audio sink: the output did not open ({e})");
                None
            }
        }
    }

    fn on_event(&mut self, ev: LeSinkEvent) {
        match ev {
            LeSinkEvent::Config { generation, config } => self.configure(generation, &config),
            LeSinkEvent::Sdu { stream, sequence, status, data } => {
                let Some(dec) = self.decoder.as_mut() else { return };
                self.pcm.clear();
                dec.push(stream, sequence, status, &data, &mut self.pcm);
                *self.counters.lock().unwrap_or_else(|e| e.into_inner()) = dec.counters();
                if self.pcm.is_empty() {
                    return;
                }
                let rate = dec.sample_rate();
                if self.channel.as_ref().is_some_and(|c| c.lost() || c.ended()) {
                    self.channel = None;
                    self.channel_rate = 0;
                    self.next_open = Instant::now() + REOPEN_EVERY;
                }
                if self.channel.is_none() && Instant::now() >= self.next_open {
                    self.channel = self.open_channel(rate);
                    if self.channel.is_some() {
                        self.channel_rate = rate;
                    }
                    if self.channel.is_none() {
                        self.next_open = Instant::now() + REOPEN_EVERY;
                    }
                }
                if let Some(ch) = self.channel.as_mut() {
                    self.bytes.clear();
                    self.bytes.extend(self.pcm.iter().flat_map(|s| s.to_le_bytes()));
                    ch.push(&self.bytes);
                }
            }
            LeSinkEvent::Stopped => {
                self.decoder = None;
                self.next_open = Instant::now();
                tracing::info!("LE Audio sink: stream stopped");
                let _ = self.events.send(ServiceEvent::Sink);
            }
        }
    }

    fn configure(&mut self, generation: u32, config: &LeSinkConfig) {
        let cfg = SinkConfig {
            sample_rate: config.sample_rate,
            frame_us: config.frame_us,
            streams: config
                .streams
                .iter()
                .map(|s| StreamConfig { channels: s.channels, allocation: s.allocation, octets: s.octets })
                .collect(),
        };
        let same_rate =
            self.channel_rate == config.sample_rate && self.channel.as_ref().is_some_and(|c| !c.lost() && !c.ended());
        if !same_rate && let Some(ch) = self.channel.take() {
            ch.close(Duration::from_millis(200));
            self.channel_rate = 0;
        }
        self.decoder = None;
        self.next_open = Instant::now();
        match LeSinkDecoder::new(&cfg) {
            Ok(dec) => {
                tracing::info!(
                    "LE Audio sink: decoding LC3 {} Hz, {} us, streams {:?} (generation {generation})",
                    config.sample_rate,
                    config.frame_us,
                    config.streams.iter().map(|s| (s.channels, s.allocation, s.octets)).collect::<Vec<_>>()
                );
                let rate = dec.sample_rate();
                *self.counters.lock().unwrap_or_else(|e| e.into_inner()) = SinkCounters::default();
                self.decoder = Some(dec);
                if !same_rate {
                    self.channel = self.open_channel(rate);
                    if self.channel.is_some() {
                        self.channel_rate = rate;
                    }
                    if self.channel.is_none() {
                        self.next_open = Instant::now() + REOPEN_EVERY;
                    }
                }
            }
            Err(e) => {
                tracing::warn!("LE Audio sink: cannot decode the configuration: {e}");
            }
        }
    }
}

fn stop_run(mut run: Run) {
    run.host.le_sink_disable();
    run.stop.store(true, Ordering::Release);
    if let Some(t) = run.thread.take() {
        let _ = t.join();
    }
}

impl LeSinkTool {
    /// Turns the tool on with `host` (its stack), playing to `output`. Err:
    /// the stack did not answer or the decode thread could not start.
    pub fn start(
        &self,
        host: Arc<dyn Host>,
        output: SinkOutput,
        events: std::sync::mpsc::Sender<ServiceEvent>,
    ) -> Result<(), String> {
        let _one = self.starting.lock().unwrap_or_else(|e| e.into_inner());
        let mut slot = self.run.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(old) = slot.take() {
            stop_run(old);
        }
        let (tx, rx) = mpsc::sync_channel(QUEUE_EVENTS);
        let setup = LeSinkSetup { media: tx };
        let Some(shared) = host.le_sink_enable(setup) else {
            // le_run times out after 3 s; the queued enable may still run,
            // so queue a disable after it before giving up
            host.le_sink_disable();
            return Err("the LE Audio stack did not answer (LE Audio off or no ISO buffers)".into());
        };
        let output_id = match &output {
            SinkOutput::Device(id) => id.clone(),
            SinkOutput::Wav(_) => String::new(),
        };
        let stop = Arc::new(AtomicBool::new(false));
        let counters = Arc::new(Mutex::new(SinkCounters::default()));
        let decode = Decode {
            rx,
            stop: stop.clone(),
            output,
            counters: counters.clone(),
            events,
            decoder: None,
            channel: None,
            channel_rate: 0,
            next_open: Instant::now(),
            pcm: Vec::new(),
            bytes: Vec::new(),
            next_report: Instant::now() + REPORT_EVERY,
        };
        let thread = match pipeline::path_thread::builder("le-sink-decode").spawn(move || decode.run()) {
            Ok(thread) => thread,
            Err(e) => {
                host.le_sink_disable();
                return Err(format!("cannot start the decode thread: {e}"));
            }
        };
        *slot = Some(Run { host, shared, output: output_id, stop, counters, thread: Some(thread) });
        Ok(())
    }

    /// Turns the tool off (nothing when it is off)
    pub fn stop(&self) {
        let _one = self.starting.lock().unwrap_or_else(|e| e.into_inner());
        let run = self.run.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(run) = run {
            stop_run(run);
        }
    }

    /// The tool is on
    pub fn on(&self) -> bool {
        let slot = self.run.lock().unwrap_or_else(|e| e.into_inner());
        slot.as_ref().is_some_and(|r| !r.ended())
    }

    /// The tool's state and counters; None while it is off
    pub fn status(&self) -> Option<LeSinkStatus> {
        let slot = self.run.lock().unwrap_or_else(|e| e.into_inner());
        let run = slot.as_ref().filter(|r| !r.ended())?;
        let s = run.shared.state();
        if !s.on {
            return None;
        }
        let c = *run.counters.lock().unwrap_or_else(|e| e.into_inner());
        Some(LeSinkStatus {
            on: s.on,
            visible: s.visible,
            connected: s.connected,
            streaming: s.streaming,
            remote: s.remote,
            config: s.config,
            packets: run.shared.packets.load(Ordering::Relaxed),
            bytes: run.shared.bytes.load(Ordering::Relaxed),
            dropped: run.shared.dropped.load(Ordering::Relaxed),
            frames: c.frames,
            concealed: c.concealed,
            errors: c.errors,
            output: run.output.clone(),
        })
    }
}
