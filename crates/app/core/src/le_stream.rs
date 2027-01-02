//! An LE Audio streaming session: v1's
//! A2dpService::le_audio_streaming_thread_inner (a2dp_service_le_audio.cpp),
//! on the session thread of [`crate::Service`] for a [`StreamRequest`] whose
//! `le` is Some.
//!
//! Same lifecycle as the A2DP session ([`crate::stream`]): refuse when the
//! setting is off (error.le_audio_disabled) or the capture mode is "app"
//! (error.le_audio_capture); BTstack up with `HostConfig::le_audio` (wait
//! up to 5 s for `bt_api::LeCentral::le_ready`, else error.le_audio_unavailable);
//! find and connect the device and the extra devices (`le_find` first for
//! the address type, then `le_connect`; error.le_audio_connect); the stream
//! request from `LeRequest` (preset -> preset order, low latency ->
//! `le_set_low_latency`); `le_start_stream` (error.le_audio_stream);
//! capture at the LC3 rate into pipeline's LE encode thread, which pushes
//! SDU sets into the returned sink; VolumeSync against
//! `le_remote_volume` / `le_request_volume` (the LeHeadphones target) when
//! a module knows a volume; on `le_stream_lost` stop and set the stream up
//! again ("LE Audio stream restored"; up to 10 times); on stop
//! `le_stop_stream` and `le_disconnect_all`.
//!
//! [`LeAudioPath`] (capture -> LE encode thread -> the stream's SDU sink) is
//! shared with the command line's LE Audio flow (cli.rs), as is
//! [`LeMicPath`] (the headset microphone of a conversational stream:
//! `LeRequest::headset_mic`; the stream's received SDUs -> pipeline's
//! le-decode thread -> the output [`crate::voice`] resolves: the voice
//! link's renderer at the source rate, or a WAV file).

use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use crate::le_request::LeRequest;
use audio_capture::{ClockRate, Format, Running};
use bt_api::{GattClient, Host, LeAddr, LeCentral, LeDeviceId, LeStreamRequest, LeStreamStarted};
use le_audio::broadcast::{self, BroadcastConfig};
use le_audio::defs::{LOCATION_FRONT_LEFT, LOCATION_FRONT_RIGHT};
use le_audio::plan::StreamPlan;
use le_audio::sdu_queue::SduSet;
use media_queue::{LeRxHandle, LeSduSink, LinkStats};
use pipeline::BufferPreset;
use pipeline::le::{LePipeline, LePipelineConfig};
use pipeline::le_rx::{LeRxPipeline, MicCounters, PcmOut};
use voice_link::PcmProducer;

use crate::capture_path::{CapturePath, Overrides, encode};
use crate::default_output::DefaultDeviceGuard;
use crate::messages::Msg;
use crate::mute_output::OutputMute;
use crate::pc_link::RemoteMic;
use crate::report::SessionReport;
use crate::service::Inner;
use crate::stream::{DiscontinuityLog, SourceRequest, StreamInfo, StreamRequest, StreamState, VolumeSync};
use crate::voice::{CallBuffer, MicOutput, MicTarget, mic_conflict, resolve_mic_output};

/// Waits for the LE core after BTstack started (v1: 50 x 100 ms)
const READY_WAIT: Duration = Duration::from_secs(5);
/// `le_find` before connecting, for the address type and name (v1 GUI)
const FIND_TIMEOUT: Duration = Duration::from_secs(8);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// The link to a device just seen: up by then, or looked for again (its
/// address may have changed), [`LINK_TRIES`] times in all
const LINK_TIMEOUT: Duration = Duration::from_secs(4);
const LINK_TRIES: u32 = 3;
/// Set-ups after a lost stream (v1's command line; its GUI tried 10 times,
/// up to 40 s each)
const RECONNECT_ATTEMPTS: u32 = 3;
const RECONNECT_WAIT: Duration = Duration::from_secs(3);
/// Consecutive "no answer at that address" reconnect failures before a
/// device is reset over classic ([`classic_kick`], `le_relink_via_classic`)
const RELINK_NO_ANSWER_THRESHOLD: u32 = 2;
/// At most this many classic kicks in one reconnect episode (bounded so a
/// device that never comes back over LE is not kicked without end)
const RELINK_CLASSIC_MAX_KICKS: u32 = 2;
/// After the classic kick, let the device's radio settle before LE is tried
const RELINK_CLASSIC_COOLDOWN: Duration = Duration::from_millis(1500);
/// One scan for headphones that were turned off; short to see a stop
const OFF_FIND: Duration = Duration::from_secs(2);
/// [`Rejoin`]: the look for a set member missing from the stream
const REJOIN_FIRST: Duration = Duration::from_secs(3);
const REJOIN_EVERY: Duration = Duration::from_secs(4);
const REJOIN_MAX: Duration = Duration::from_secs(60);
const REJOIN_SCAN: Duration = Duration::from_millis(1500);
/// A member that leaves again this soon after it joined is waited for longer
/// ([`Rejoin`])
const REJOIN_SETTLE: Duration = Duration::from_secs(30);
/// CSIP's look for the other members at set-up when one that comes later
/// joins the stream anyway ([`member_wait`])
const MEMBER_WAIT: Duration = Duration::from_secs(3);
/// The same where a stream lost is set up again: the sound first, the other
/// member joins
const MEMBER_WAIT_RECONNECT: Duration = Duration::from_secs(1);
/// A CIS stalled within this of the start never got audio through: the
/// stream is set up again once (a MediaTek controller waits up to 10 s for
/// a CIS's first completion, bt_host's STALL_FIRST_MS_MEDIATEK)
const STALLED_START: Duration = Duration::from_secs(12);

/// Heavy loss can leave the earbuds playing different frames even when
/// both controller queues are full and report the same completion delay.
/// Wait for two clean sender reports before setting up both CIS together.
/// Only loss that lasted counts ([`HEAVY_REPORTS`] reports in a row, one a
/// second): a short burst is over before the set-up, which cuts the sound
/// again, could help.
#[derive(Default)]
struct LossRecovery {
    sets: u64,
    late: u64,
    heavy_reports: u8,
    clean_reports_needed: u8,
}

/// Sender reports in a row with heavy loss before the stream is set up again
const HEAVY_REPORTS: u8 = 3;

impl LossRecovery {
    fn observe(&mut self, sets: u64, late: u64, sinks: usize) -> bool {
        if sinks < 2 || sets < self.sets || late < self.late {
            *self = Self { sets, late, ..Self::default() };
            return false;
        }
        let frames = sets - self.sets;
        if frames == 0 {
            return false;
        }
        let dropped = late - self.late;
        self.sets = sets;
        self.late = late;
        // A quarter of the SDUs in a report, with enough frames to
        // exclude short partial reports during stream setup.
        if frames >= 50 && dropped * 4 >= frames * sinks as u64 {
            self.heavy_reports = self.heavy_reports.saturating_add(1);
            if self.heavy_reports >= HEAVY_REPORTS {
                self.clean_reports_needed = 2;
            }
            return false;
        }
        if frames >= 50 {
            self.heavy_reports = 0;
        }
        if self.clean_reports_needed > 0 {
            if dropped > 0 {
                self.clean_reports_needed = 2;
            } else if frames >= 50 {
                self.clean_reports_needed -= 1;
                return self.clean_reports_needed == 0;
            }
        }
        false
    }
}

/// At least this long between two joint restarts of the CIS
const RESTART_COOLDOWN: Duration = Duration::from_secs(60);
/// Doublings of the wait at most: 32 minutes
const RESYNC_MAX_DOUBLINGS: u32 = 5;
/// No request for a resync for this long: the last one helped. One that did
/// not is usually asked for again within half a minute (`IsoSender`'s windows).
const RESYNC_HELPED: Duration = Duration::from_secs(300);

/// When the CIS may be restarted together. A restart cuts the sound, and a
/// controller or link that keeps one CIS late asks for one again and again:
/// each resync that did not help doubles the wait for the next.
#[derive(Default)]
struct RestartBackoff {
    last: Option<Instant>,
    /// Resyncs since the CIS last stayed in line
    resyncs: u32,
    /// When a resync was last asked for
    asked: Option<Instant>,
    /// Logged that the request at hand has to wait
    held: bool,
}

impl RestartBackoff {
    /// How long a restart has to wait yet, for this look at the stream.
    /// One after heavy loss (`recovered`) waits the plain cooldown.
    fn wait(&mut self, now: Instant, recovered: bool, resync: bool) -> Duration {
        if self.asked.is_none_or(|at| now.duration_since(at) >= RESYNC_HELPED) {
            self.resyncs = 0;
            self.held = false;
        }
        if resync {
            self.asked = Some(now);
        }
        let doublings = if recovered { 0 } else { self.resyncs.saturating_sub(1).min(RESYNC_MAX_DOUBLINGS) };
        self.last
            .map_or(Duration::ZERO, |at| (RESTART_COOLDOWN * (1 << doublings)).saturating_sub(now.duration_since(at)))
    }

    fn restarted(&mut self, now: Instant, resync: bool) {
        self.last = Some(now);
        self.resyncs = self.resyncs.saturating_add(u32::from(resync));
        self.held = false;
    }
}

/// A member that left this recently may still advertise on its way off
const JUST_LEFT: Duration = Duration::from_secs(5);
/// How long the rest of a set is looked for when its last earbud left,
/// before Windows plays through the device before
const SWAP_FIND: Duration = Duration::from_secs(3);
/// Broadcast presets of stream.start_broadcast's qualities: high (48 kHz)
/// and standard (24 kHz)
pub use le_audio::broadcast::{
    DEFAULT_PRESET as BROADCAST_PRESET_HQ, MID_PRESET as BROADCAST_PRESET_MQ, STANDARD_PRESET as BROADCAST_PRESET_SQ,
};
/// The codec name the UI shows (v1)
pub const CODEC_NAME: &str = "LC3 (LE Audio)";

/// The codec name a stream reports: [`CODEC_NAME`], or a vendor codec's
/// ("Game Mode (LE Audio)")
fn codec_name(plan: &le_audio::plan::StreamPlan) -> String {
    plan.preset.vendor.map_or_else(|| CODEC_NAME.into(), |v| format!("{} (LE Audio)", v.name))
}

/// The silence set of a plan for `bt_api::LeUnicast::le_start_stream`: one encoded
/// silent LC3 SDU per CIS
pub fn le_silence_set(plan: &StreamPlan) -> SduSet {
    pipeline::le::silence_set(plan)
}

/// v1's statistics line of the command line ("LE Audio: N SDU sets sent (M
/// SDUs), E encoded, S silence, U underruns, D dropped, X send errors")
pub fn le_stats_line(s: &bt_api::LeStreamStats) -> String {
    le_audio::sdu_queue::SendCounters {
        sets_encoded: s.sets_encoded,
        sets_sent: s.sets_sent,
        sdus_sent: s.sdus_sent,
        silence_sets: s.silence_sets,
        underruns: s.underruns,
        overflows: s.overflows,
        send_errors: s.send_errors,
    }
    .stats_message()
}

/// What an LE Audio stream was set up with (the UI's stream details)
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct LeStreamDetails {
    /// BAP preset ("48_4_2"; GMAP low latency "48_4_gr")
    pub preset: String,
    pub frame_us: u32,
    /// LC3 octets per channel and frame
    pub octets: u32,
    /// Connected isochronous streams
    pub cis: u32,
    /// Devices streamed to (both earbuds of a coordinated set: 2)
    pub devices: u32,
    /// The GMAP low-latency configuration
    pub low_latency: bool,
    /// English, v1's StreamPlan::describe
    pub summary: String,
    /// The presentation delay set up (the device's, decoding included), us
    pub presentation_delay_us: u32,
    /// LC3's algorithmic delay, us ([`lc3_delay_us`])
    pub codec_delay_us: u32,
    /// The microphone (source) preset in a duplex, "" with no microphone side,
    /// and its frame / octets (0 then). The codec tester shows it next to the
    /// sink preset so both applied directions are explicit.
    pub mic_preset: String,
    pub mic_frame_us: u32,
    pub mic_octets: u32,
    /// The sink sampling rate (Hz), the configured max transport latency (ms)
    /// and the microphone side's rate (0 with no microphone): for the
    /// FlooCast/FMA120 read-out (rate | encode + transport + decode).
    pub rate_hz: u32,
    pub transport_ms: u32,
    pub mic_rate_hz: u32,
}

/// LC3's algorithmic delay: a frame and the look-ahead of its transform (4
/// ms for 7.5 ms frames, 2.5 ms for 10 ms frames; LC3 1.0 3.1.2)
pub fn lc3_delay_us(frame_us: u32) -> u32 {
    frame_us + if frame_us == 7500 { 4000 } else { 2500 }
}

impl LeStreamDetails {
    pub fn of(started: &LeStreamStarted) -> LeStreamDetails {
        let status = &started.status;
        let plan = &status.plan;
        // Each configuration (a matrix broadcast's rear may run at another)
        let mut presets: Vec<&str> = Vec::new();
        for c in plan.sink_cis() {
            let name = plan.preset_of(c).name.as_str();
            if !presets.contains(&name) {
                presets.push(name);
            }
        }
        LeStreamDetails {
            preset: if presets.is_empty() { plan.preset.name.clone() } else { presets.join(" + ") },
            frame_us: plan.preset.frame_us.into(),
            octets: plan.max_octets().into(),
            cis: plan.cis.len() as u32,
            devices: status.devices.len() as u32,
            low_latency: plan.preset.name.ends_with("_gr"),
            summary: status.summary.clone(),
            presentation_delay_us: plan.presentation_delay_us,
            // A vendor codec (Game Mode): its frame (no LC3 look-ahead)
            codec_delay_us: if plan.preset.vendor.is_some() {
                plan.preset.frame_us.into()
            } else {
                lc3_delay_us(plan.preset.frame_us.into())
            },
            mic_preset: plan.source.as_ref().map(|s| s.preset.name.to_string()).unwrap_or_default(),
            mic_frame_us: plan.source.as_ref().map_or(0, |s| u32::from(s.preset.frame_us)),
            mic_octets: plan.source.as_ref().map_or(0, |s| u32::from(s.preset.octets)),
            rate_hz: plan.preset.sampling_hz,
            transport_ms: plan.preset.max_transport_latency_ms.into(),
            mic_rate_hz: plan.source.as_ref().map_or(0, |s| s.preset.sampling_hz),
        }
    }
}

/// Audio into a running LE stream: capture (or the test tone) at the LC3
/// rate (WASAPI converts to it), the LE encode thread (downmix, resample if
/// still needed, LC3 per channel), the SDU sets into the stream's sink
pub struct LeAudioPath {
    path: CapturePath<LePipeline>,
    rate: u32,
}

/// Where a stream's audio goes: what it passes on the way differs
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeAudioTo {
    /// A device (earbuds, headphones): with the crossfeed
    Device,
    /// A broadcast: without a matrix, with the fronts' EQ and width of its
    /// settings after the downmix
    Broadcast,
}

/// The stream's queue, whose clock KikuLink's own cable follows. The
/// encode thread then has nothing to correct, and no sample is resampled.
struct PacedSink {
    sink: LeSduSink,
    /// Known once the capture runs
    clock: Arc<OnceLock<ClockRate>>,
}

impl pipeline::le::SduSink for PacedSink {
    fn pacing_ppm(&self) -> i32 {
        let ppm = self.sink.pacing_ppm();
        if self.clock.get().is_some_and(|c| c.follow(ppm)) { 0 } else { ppm }
    }

    fn push(&self, set: SduSet) {
        self.sink.push(set);
    }

    fn spare(&self) -> Option<SduSet> {
        self.sink.spare()
    }
}

impl LeAudioPath {
    /// Starts capture and encoding for the stream `started` (`to`: a
    /// device or a broadcast; `mix`: the matrix mixer, else the fixed
    /// downmix; `gain`: the
    /// broadcast's volume, else the audio as it comes; `channels`: the
    /// device's channel settings, else as planned)
    pub fn start(
        source: &SourceRequest,
        started: &LeStreamStarted,
        stats: Arc<LinkStats>,
        to: LeAudioTo,
        mix: Option<pipeline::mix::MixHandle>,
        gain: Option<pipeline::gain::GainHandle>,
        channels: Option<pipeline::channels::ChannelsHandle>,
    ) -> Result<LeAudioPath, String> {
        let plan = &started.status.plan;
        let rate = plan.top_sampling_hz();
        let test_tone = matches!(source, SourceRequest::TestTone);
        if to == LeAudioTo::Device {
            crate::volume_ramp::set_bypass(test_tone);
        }
        let clock = Arc::new(OnceLock::new());
        let sink = PacedSink { sink: started.sink.clone(), clock: clock.clone() };
        let path = CapturePath::start(source, rate, &Overrides, |format, channel_mask| {
            tracing::info!(
                "LE Audio: capture {} Hz, {} channel(s), {:?} -> LC3 at {rate} Hz",
                format.sample_rate,
                format.channels,
                format.sample_format
            );
            LePipeline::start(
                LePipelineConfig {
                    plan: plan.clone(),
                    input: crate::stream::input_format(format),
                    channel_mask,
                    buffer: BufferPreset::Standard,
                    media_eq: Some(crate::media_eq::handle()),
                    // A stream to a device only: a broadcast has none
                    crossfeed: (to == LeAudioTo::Device).then(crate::crossfeed::handle),
                    balance: (to == LeAudioTo::Device).then(crate::balance::handle),
                    // A broadcast without a matrix: the fronts' EQ and width of
                    // the broadcast's settings after the downmix
                    stereo_post: (to == LeAudioTo::Broadcast && mix.is_none())
                        .then(|| crate::matrix_mix::handle(crate::matrix_mix::Target::Auracast)),
                    mix,
                    gain: gain.or_else(|| (to == LeAudioTo::Device).then(crate::ducking::handle)),
                    channels,
                    volume_ramp: (to == LeAudioTo::Device).then(crate::volume_ramp::handle),
                },
                sink,
                stats,
            )
            .map(|e| encode(e, LePipeline::stop))
        })?;
        if let Some(running) = path.running() {
            let _ = clock.set(running.clock());
        }
        Ok(LeAudioPath { path, rate })
    }

    /// The captured speakers (dwChannelMask)
    pub fn channel_mask(&self) -> u32 {
        self.path.channel_mask()
    }

    /// An earbud is left alone (it plays what the device's channel
    /// settings say for that) or the plan's channels again
    pub fn set_alone(&self, on: bool) {
        if let Some(p) = self.path.pipeline() {
            p.set_alone(on);
        }
    }

    /// The captured format
    pub fn format(&self) -> Format {
        self.path.format()
    }

    /// The LC3 rate
    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// Gaps WASAPI reported in the captured audio
    pub fn discontinuities(&self) -> u64 {
        self.path.running().map_or(0, Running::discontinuities)
    }

    /// Producer first, then the encode thread
    pub fn stop(mut self) {
        self.stop_now();
    }

    pub(crate) fn stop_now(&mut self) {
        self.path.stop();
    }
}

/// The le-decode thread's output: the voice link's queue in front of the
/// [`MicOutput`] (the renderer's drift control absorbs the headset's clock;
/// the decode thread has none of its own), and the paired sending PCs that
/// ask for the microphone (PC audio link; RemoteMic never waits)
struct ProducerOut {
    out: PcmProducer,
    remote: Option<(Arc<RemoteMic>, u32)>,
}

impl PcmOut for ProducerOut {
    fn push(&mut self, mono_i16: &[i16]) {
        if let Some((remote, rate)) = &self.remote {
            remote.push(*rate, 1, mono_i16);
        }
        // What does not fit counts as the queue's overflow
        self.out.push(mono_i16);
    }
}

/// The headset microphone of a running LE stream: the received SDUs
/// decoded on pipeline's le-decode thread into the [`MicOutput`] (rendered
/// at the source rate, or a WAV file)
pub struct LeMicPath {
    pipeline: Option<LeRxPipeline>,
    output: Option<MicOutput>,
    target: MicTarget,
    rate: u32,
    frame_us: u32,
    /// The codec key the UI shows: "lc3", or "le" for a vendor codec (Game
    /// Mode's microphone)
    codec: &'static str,
}

impl LeMicPath {
    /// Opens `target` at the stream's source rate and starts decoding into
    /// it, through the processing `dsp` asks for (and into `remote`, the
    /// PC audio link's sending PCs that ask for it)
    pub fn start(
        rx: LeRxHandle,
        target: &MicTarget,
        dsp: voice_link::MicDsp,
        remote: Option<Arc<RemoteMic>>,
    ) -> Result<LeMicPath, String> {
        let rate = rx.sample_rate;
        let frame_us = rx.frame_us;
        let codec = if rx.vendor.is_some() { "le" } else { "lc3" };
        let mut output = MicOutput::open(target, rate, CallBuffer::now())?;
        let mut producer = output.producer().ok_or("the microphone output has no producer")?;
        producer.set_processing(voice_link::mic_processing(dsp, rate));
        let out = ProducerOut { out: producer, remote: remote.map(|r| (r, rate)) };
        let pipeline = LeRxPipeline::start(rx, Box::new(out))?;
        tracing::info!("LE Audio: microphone to {target} at {rate} Hz");
        Ok(LeMicPath { pipeline: Some(pipeline), output: Some(output), target: target.clone(), rate, frame_us, codec })
    }

    /// The microphone's sampling rate
    pub fn rate(&self) -> u32 {
        self.rate
    }

    pub fn target(&self) -> &MicTarget {
        &self.target
    }

    /// What the UI shows while it runs
    pub fn status(&self) -> ipc::VoiceStatus {
        ipc::VoiceStatus {
            codec: self.codec.into(),
            link: "le".into(),
            rate: self.rate,
            mic_device_id: self.target.device_id().to_string(),
            frame_us: self.frame_us,
        }
    }

    /// The render device went away or failed: why
    pub fn ended(&self) -> Option<String> {
        self.output.as_ref().and_then(MicOutput::ended)
    }

    pub fn stats(&self) -> MicCounters {
        self.pipeline.as_ref().map(LeRxPipeline::stats).unwrap_or_default()
    }

    /// Renderer counters for the active LE Audio microphone endpoint
    pub fn render_stats(&self) -> Option<voice_link::RenderStats> {
        self.output.as_ref().and_then(MicOutput::render_stats)
    }

    /// Ends the decode thread, then the output (a WAV file is finished)
    pub fn stop(mut self) -> MicCounters {
        self.halt()
    }

    fn halt(&mut self) -> MicCounters {
        let counters = self.pipeline.take().map(LeRxPipeline::stop).unwrap_or_default();
        if let Some(o) = self.output.take() {
            tracing::debug!("LE Audio: microphone output: {}", o.describe());
        }
        counters
    }
}

impl Drop for LeMicPath {
    fn drop(&mut self) {
        self.halt();
    }
}

/// The microphone of a just started stream into `target` (the `stream`th of
/// the session: [`MicTarget::nth`]). Ok(None): the stream has none (none
/// asked for, or the plan found none); Err: the output did not open.
pub fn start_mic(
    started: &mut LeStreamStarted,
    target: &MicTarget,
    stream: u32,
    dsp: voice_link::MicDsp,
    remote: Option<Arc<RemoteMic>>,
) -> Result<Option<LeMicPath>, String> {
    let Some(rx) = started.rx.take() else { return Ok(None) };
    LeMicPath::start(rx, &target.nth(stream), dsp, remote).map(Some).inspect_err(|e| {
        tracing::error!("LE Audio: microphone: {e}");
    })
}

/// Where the microphone of an LE request goes, checked before the stream is
/// set up (`headset_mic`: the request's mode is not off; for Auto, where the
/// microphone goes once an app records): Ok(None) when none is asked for;
/// Err the status message when it cannot be (no output device, or one that
/// feeds the capture: the stream then plays without the microphone)
pub fn le_mic_target(
    headset_mic: bool,
    mic_output: Option<&str>,
    source: &SourceRequest,
) -> Result<Option<MicTarget>, Msg> {
    if !headset_mic {
        return Ok(None);
    }
    let Some(target) = resolve_mic_output(mic_output) else {
        tracing::warn!("LE Audio: no output device for the microphone, streaming without it");
        return Err(Msg::new("status.headset_mic_output_failed"));
    };
    if let Some(key) = mic_conflict(&target, source) {
        tracing::warn!("LE Audio: the microphone output {target} feeds the stream ({source}), streaming without it");
        return Err(Msg::new(key));
    }
    Ok(Some(target))
}

/// The stream request of an [`LeRequest`]: an explicit preset is the only
/// one tried. GMAP low latency: the request's flag or (from a profile) the
/// setting, not with an explicit preset. The headset microphone on On asks
/// for the conversational configuration; Auto starts without it and adds it
/// while an app records ([`LeAutoMic`]).
/// Developer mode's settings for LE Audio streams (service.rs apply_dev_overrides)
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LeDebug {
    /// The microphone's preset, taken as it is; empty: as planned
    pub mic_preset: String,
    /// The media preset, taken as it is (no low latency); empty: as planned
    pub media_preset: String,
    /// Both presets: the media one with the Game context next to the
    /// microphone's (issue #743)
    pub game_context: bool,
    /// The retry without the microphone stays on the same link
    pub retry_same_link: bool,
}

static LE_DEBUG: std::sync::Mutex<LeDebug> = std::sync::Mutex::new(LeDebug {
    mic_preset: String::new(),
    media_preset: String::new(),
    game_context: false,
    retry_same_link: false,
});

pub(crate) fn set_debug(d: LeDebug) {
    *LE_DEBUG.lock().unwrap_or_else(|e| e.into_inner()) = d;
}

fn debug() -> LeDebug {
    LE_DEBUG.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The presets every device takes, less those the headphones' profile sets
/// for themselves (`media`: theirs for this request, `mic`: their
/// microphone's)
fn device_first(d: &LeDebug, media: Option<&String>, mic: Option<&String>) -> LeDebug {
    LeDebug {
        media_preset: if media.is_some() { String::new() } else { d.media_preset.clone() },
        mic_preset: if mic.is_some() { String::new() } else { d.mic_preset.clone() },
        ..d.clone()
    }
}

/// The LC3 cards' presets into the request
fn apply_debug(request: &mut LeStreamRequest, d: &LeDebug) {
    if !d.mic_preset.is_empty() {
        request.source_preset_order = vec![d.mic_preset.clone()];
        request.source_preset_exact = true;
    }
    if !d.media_preset.is_empty() {
        request.preset_order = vec![d.media_preset.clone()];
        request.sinks_follow_microphone = false;
        // A forced game preset carries the Game context even without the
        // microphone (sink-only _gr/_gs), so it is not played as plain Media.
        request.contexts = sink_preset_context(&d.media_preset);
        // Planned only with the microphone in the stream
        if d.game_context && !d.mic_preset.is_empty() {
            request.duplex_sinks = manual_game_duplex(&d.media_preset, &d.mic_preset);
        }
    }
}

/// The log line of a stream that failed with the sinks apart from the
/// microphone (bt_api::LeUnicast::le_duplex_failed), before it is tried the usual way
pub fn duplex_failed_line(why: &str) -> String {
    format!("the stream with the Game context next to the microphone failed ({why}): trying the usual configuration")
}

/// The log line of a stream that failed with LC3 LL's 7.5 ms presets put
/// first (bt_api::LeUnicast::le_short_frames_failed), before 10 ms frames are tried
pub fn short_frames_failed_line(why: &str) -> String {
    format!("the stream with 7.5 ms frames failed ({why}): trying 10 ms frames first")
}

/// The log line of a stream that failed with a device's channels over two
/// CIS (bt_api::LeUnicast::le_split_failed), before it is tried over one
pub fn split_failed_line(why: &str) -> String {
    format!("the stream over two CIS to one device failed ({why}): trying a preset that fits one CIS")
}

/// LC3 manual's Game context: the headphones at `sink` with the Game
/// context next to the microphone at exactly `mic` (Conversational), as a
/// whole or not at all. None: `mic` is not a preset.
pub fn manual_game_duplex(sink: &str, mic: &str) -> Option<le_audio::plan::DuplexSinks> {
    let source_rate = le_audio::presets::PresetTable::new().find(mic)?.sampling_hz;
    Some(le_audio::plan::DuplexSinks {
        presets: vec![sink.to_owned()],
        contexts: le_audio::defs::CONTEXT_GAME,
        source_rate,
        source_preset: Some(mic.to_owned()),
        one_cis: false,
    })
}

/// The headphones' own "Game audio with the microphone": their profile's
/// two presets as [`manual_game_duplex`]. Used whenever the profile has
/// them, as its presets are: behind a developer feature's switch, the
/// presets were used and this switch was not (PR #809).
fn profile_game_duplex(le: &LeRequest) -> Option<le_audio::plan::DuplexSinks> {
    if !le.call_game {
        return None;
    }
    manual_game_duplex(le.preferred_call_preset.as_ref()?, le.preferred_mic_preset.as_ref()?)
}

/// The request with the microphone without the profile's presets for it
/// (the automatic choice, or the LC3 cards' presets every device
/// takes): what a stream is tried with after the profile's presets failed
/// next to the microphone. None: the profile has none.
fn automatic_call_request(le: &LeRequest, d: &LeDebug) -> Option<LeStreamRequest> {
    if le.preferred_call_preset.is_none() && le.preferred_mic_preset.is_none() {
        return None;
    }
    let (mut request, _) =
        stream_request(&LeRequest { preferred_preset: None, preferred_mic_preset: None, ..le.clone() });
    request.conversational = true;
    apply_debug(&mut request, d);
    Some(request)
}

/// The log line of a stream with the microphone that failed with the
/// profile's presets, before it is tried with the automatic ones
pub fn profile_presets_failed_line(why: &str) -> String {
    format!("the stream with the profile's presets next to the microphone failed ({why}): trying the automatic ones")
}

/// Microphone SDUs after which a stream with the Game context next to the
/// microphone is checked for a silent microphone (about 1.5 s of 10 ms
/// frames)
const GAME_MIC_CHECK_SDUS: u64 = 150;

/// The microphone of a stream with the Game context on the sinks delivers
/// nothing usable: SDUs arrive and not one frame was decoded (a
/// WH-1000XM6 sends every SDU with a bad status then and works with
/// Conversational, PR #809)
fn game_mic_silent(c: &pipeline::le_rx::MicCounters) -> bool {
    c.sdus >= GAME_MIC_CHECK_SDUS && c.decoded == 0
}

/// The Streaming Audio Context a chosen sink preset asks for: Game for the
/// GMAP game presets (`_gr` to the headset, `_gs` its microphone) and the
/// vendor game codec, Media otherwise. A conversational stream's
/// Conversational context is chosen in the plan from the microphone, not
/// here; the plan also forces Game for the vendor codec on its own.
fn sink_preset_context(preset: &str) -> u16 {
    if preset.ends_with("_gr") || preset.ends_with("_gs") || preset.starts_with("game") {
        le_audio::defs::CONTEXT_GAME
    } else {
        le_audio::defs::CONTEXT_MEDIA
    }
}

pub(crate) fn stream_request(le: &LeRequest) -> (LeStreamRequest, bool) {
    let mut request = LeStreamRequest::default();
    if let Some(p) = &le.preset {
        request.preset_order = vec![p.clone()];
        // An explicit preset is the sinks' one, microphone or not
        request.sinks_follow_microphone = false;
        // A game preset asks for the Game context even sink-only, so the
        // headphones route it to their low-latency game path (issue: the
        // "lost game branch" where _gr played as plain Media LC3).
        request.contexts = sink_preset_context(p);
    }
    // The profile's own preset: first, the usual ones after it
    let preferred = le.preset.is_none().then_some(le.preferred_preset.as_ref()).flatten();
    if let Some(p) = preferred {
        request.preset_order.retain(|x| x != p);
        request.preset_order.insert(0, p.clone());
        request.sinks_follow_microphone = false;
        request.contexts = sink_preset_context(p);
    }
    if let Some(p) = &le.preferred_mic_preset {
        request.source_preset_order.retain(|x| x != p);
        request.source_preset_order.insert(0, p.clone());
    }
    // The codec tester's per-branch Audio Context selector forces the sink's
    // Streaming Audio Context, overriding the context the preset implies, so a
    // preset can be tested the way a real application would ask for it.
    if let Some(ctx) = le.audio_context {
        request.contexts = ctx;
    }
    // Exact (the codec tester): keep only the forced sink preset and the
    // forced microphone preset, dropping the usual fallback order, so a codec
    // that will not hold is not replaced by another. A preset must be set
    // (`preset` or `preferred_preset`) for the sink to be pinned; without a
    // microphone preset the source order is cleared (a sink-only test).
    if le.exact {
        if let Some(first) = request.preset_order.first().cloned() {
            request.preset_order = vec![first];
        }
        request.source_preset_order = le.preferred_mic_preset.iter().cloned().collect();
        request.source_preset_exact = true;
    }
    request.conversational = le.headset_mic == bt_api::HeadsetMic::On;
    request.source_rate = le.mic_rate;
    request.source_side = le.mic_side;
    // The profile's choice (or --le-low-latency); a preset chosen wins
    let low_latency = le.low_latency && le.preset.is_none() && preferred.is_none();
    (request, low_latency)
}

/// The LC3 choice of `next` (LC3 or LC3 LL, the profile's presets) into the
/// session's request `le`: what [`Service::change_le_codec`] changes in
/// place. The devices, the microphone and its output stay the session's.
///
/// [`Service::change_le_codec`]: crate::service::Service::change_le_codec
pub(crate) fn take_codec_choice(le: &mut LeRequest, next: &LeRequest) {
    le.low_latency = next.low_latency;
    le.preferred_preset = next.preferred_preset.clone();
    le.preferred_call_preset = next.preferred_call_preset.clone();
    le.call_game = next.call_game;
    le.preferred_mic_preset = next.preferred_mic_preset.clone();
    le.mic_side = next.mic_side;
}

/// How long nobody must record (after [`crate::voice::AutoWatch`]'s own
/// hold-off) before an LE stream on Auto drops its microphone. Setting the
/// stream up again is a gap in the sound, so an app that opens the
/// microphone again soon does not cost two (issue #86).
const LE_AUTO_IDLE: Duration = Duration::from_secs(3);

/// How often Auto looks up the microphone's output again while an app
/// records and that output feeds the stream (issue #674)
const AUTO_RECHECK: Duration = Duration::from_secs(2);

/// Auto for an LE stream: the stream starts without the microphone and is
/// set up again with it while an app records from the microphone's output,
/// as the voice link of a classic stream opens (issue #86: Auto as On kept
/// the microphone open and the sinks at its preset all the time)
#[derive(Debug, Default)]
struct LeAutoMic {
    /// Since when nobody records while the stream has the microphone
    idle_since: Option<Instant>,
}

impl LeAutoMic {
    /// Some(true): add the microphone now (`live`: the stream has it;
    /// `recording`: an app records); Some(false): remove it, nobody has
    /// recorded for [`LE_AUTO_IDLE`]
    fn switch(&mut self, live: bool, recording: bool, now: Instant) -> Option<bool> {
        if recording || !live {
            self.idle_since = None;
            return (recording && !live).then_some(true);
        }
        let since = *self.idle_since.get_or_insert(now);
        if now.duration_since(since) >= LE_AUTO_IDLE {
            self.idle_since = None;
            Some(false)
        } else {
            None
        }
    }
}

/// The device at `addr`, its services read, has no Audio Stream Control
/// Service: whatever it advertises, it is not an LE Audio device
fn no_le_audio(devices: &[bt_api::LeDeviceInfo], addr: [u8; 6]) -> bool {
    devices.iter().any(|d| d.addr.addr == addr && d.ready && !d.has_ascs)
}

/// The LE Audio side of `address` goes: its services were read without the
/// Audio Stream Control Service, and it never streamed (no PAC records kept
/// from a stream). A device that streamed is kept: some show their LE Audio
/// services only on one of their advertising addresses (Sony's WF-1000XM6:
/// a nameless second address has the app's services only)
fn drop_le_side(
    devices: &[bt_api::LeDeviceInfo],
    addr: [u8; 6],
    address: &str,
    streamed: &std::collections::BTreeMap<String, crate::devices::LePresets>,
) -> bool {
    no_le_audio(devices, addr) && streamed.get(&address.to_uppercase()).is_none_or(|p| p.sinks.is_empty())
}

/// Why a session refuses an LE request before BTstack is touched
pub(crate) fn refusal(le_enabled: bool, source: &SourceRequest) -> Option<&'static str> {
    if !le_enabled {
        Some("error.le_audio_disabled")
    } else if matches!(source, SourceRequest::Application { .. }) {
        Some("error.le_audio_capture")
    } else {
        None
    }
}

/// LE Audio is off and `req` is an LE Audio device's: when its LE pairing
/// gave a classic link key (cross-transport key derivation, stored under its
/// public address), the classic request for it, with its classic side saved
/// so it is listed with LE Audio off. Else None (it was paired over LE
/// only, without a classic key: refused).
fn classic_instead(config_dir: &std::path::Path, req: &StreamRequest) -> Option<StreamRequest> {
    let keys = bt_store::link_keys::FileLinkKeyStore::open(&crate::paths::link_keys_file(config_dir));
    if !keys.entries().iter().any(|e| e.addr == req.device) {
        return None;
    }
    crate::devices::save_classic_sides(config_dir, keys.entries());
    Some(StreamRequest { le: None, codec: None, codec_forced: false, ..req.clone() })
}

/// Refuses the duplex a stream start failed with ([`run_session`]): the
/// vendor Game Mode one or the LC3 one. False when neither failed, or that
/// one was refused before.
fn refuse_duplex(
    vendor_failed: bool,
    lc3_failed: bool,
    vendor_refused: &std::cell::Cell<bool>,
    lc3_refused: &std::cell::Cell<bool>,
) -> bool {
    let refused = match (vendor_failed, lc3_failed) {
        (true, _) => vendor_refused,
        (_, true) => lc3_refused,
        _ => return false,
    };
    !refused.replace(true)
}

/// A reconnect failure `m` is an LE Audio device that did not answer at its
/// address: on some headphones a dropped stream leaves the ASE/CIS half-open,
/// and every LE connect then fails this way for minutes (issue: LE520pro).
/// [`connect_devices`] reports it as `error.le_audio_connect` carrying the
/// [`bt_api::LE_NO_LINK`] (or [`bt_api::LE_LINK_DOWN`]) reason.
fn no_answer_failure(m: &Msg) -> bool {
    m.key == "error.le_audio_connect" && m.args.iter().any(|a| a == bt_api::LE_NO_LINK || a == bt_api::LE_LINK_DOWN)
}

/// Briefly connect `device` over classic Bluetooth, then disconnect it: the
/// BR/EDR page resets the radio of an LE Audio device that stopped answering
/// over LE, so the LE reconnect that follows can get in. Gated by
/// `le_relink_via_classic` and only tried when the device has a classic link
/// key (`classic_instead`). The connect's own outcome does not matter — the
/// page alone is the reset — so it is logged and dropped.
fn classic_kick(inner: &Inner, host: &dyn Host, device: [u8; 6], stopped: &dyn Fn() -> bool) {
    tracing::info!("LE Audio: the device does not answer: resetting it over classic, then retrying LE");
    match host.connect(device) {
        Ok(_) => tracing::debug!("le stream: classic kick connected"),
        Err(e) => tracing::debug!("le stream: classic kick did not connect ({e:?})"),
    }
    host.disconnect();
    let until = Instant::now() + RELINK_CLASSIC_COOLDOWN;
    while Instant::now() < until && !stopped() {
        inner.wait_tick(Duration::from_millis(100));
    }
}

/// The session thread for `req` (`req.le` is Some). Returns when stopped or
/// on an error (state reported), as `stream::run` does.
pub(crate) fn run(inner: &Arc<Inner>, req: StreamRequest) {
    let mut wait_first = false;
    while run_session(inner, req.clone(), wait_first) {
        wait_first = true;
    }
}

/// Runs one LE Audio session; returns `true` when the Bluetooth stack had to
/// restart while waiting for turned-off or out-of-range earbuds (sleep or a
/// stalled controller) and the session should continue waiting on a fresh stack.
fn run_session(inner: &Arc<Inner>, req: StreamRequest, wait_first: bool) -> bool {
    if req.le.as_ref().is_some_and(|l| l.broadcast.is_some()) {
        run_broadcast(inner, req);
        return false;
    }
    let mut le = req.le.clone().unwrap_or_default();
    let addr = bt_api::addr_str(&req.device);
    tracing::info!("LE Audio stream to {addr} ({})", crate::diag::quoted(&req.device_name));
    tracing::debug!("le stream: request {:?}", req.redacted());
    let stopped = || inner.stop_requested();
    let ready = || inner.notify(StreamState::Idle, Msg::new("status.ready"));
    let session_start = Instant::now();

    if let Some(key) = refusal(inner.le_wanted(), &req.source) {
        if key == "error.le_audio_disabled"
            && let Some(classic) = classic_instead(inner.config_dir(), &req)
        {
            tracing::info!("LE Audio is off: streaming over classic with the link key of the LE pairing");
            crate::stream::run(inner, classic);
            return false;
        }
        tracing::debug!("le stream: refused ({key}), LE wanted {}, source {}", inner.le_wanted(), req.source);
        inner.notify(StreamState::Error, Msg::new(key));
        return false;
    }

    if !wait_first {
        inner.notify(StreamState::Connecting, Msg::new("status.initializing_btstack"));
    }
    let mut restart_failures = 0u32;
    let host = loop {
        if stopped() || (wait_first && !inner.reconnects(req.device)) {
            return false;
        }
        if inner.power.suspending() {
            inner.shutdown_host_for_sleep();
            if !inner.wait_for_resume() {
                return false;
            }
        }
        match inner.ensure_host() {
            Ok(h) => break h,
            Err(m) if wait_first => {
                restart_failures += 1;
                tracing::warn!("LE Audio idle wait: stack restart failed ({restart_failures}/10): {}", m.english());
                if restart_failures >= 10 {
                    inner.notify(StreamState::Error, m);
                    return false;
                }
                inner.wait_tick(RECONNECT_WAIT);
            }
            Err(m) => {
                inner.notify(StreamState::Error, m);
                return false;
            }
        }
    };
    let wait = Instant::now();
    let until = wait + READY_WAIT;
    while !host.le_ready() && Instant::now() < until && !stopped() {
        inner.wait_tick(Duration::from_millis(100));
    }
    tracing::debug!(
        "le stream: LE core ready {} after {} ms (stack up {} ms after the request)",
        host.le_ready(),
        wait.elapsed().as_millis(),
        wait.duration_since(session_start).as_millis()
    );
    if stopped() {
        ready();
        return false;
    }
    if !host.le_ready() {
        inner.notify(StreamState::Error, Msg::new("error.le_audio_unavailable"));
        return false;
    }

    // The headset microphone: its output is checked before the stream asks
    // for the conversational configuration; refused, the stream plays
    // without it and the status says why. Auto checks again each time an
    // app starts recording: the default output that fed the stream may have
    // changed since (issue #674)
    let auto = le.headset_mic == bt_api::HeadsetMic::Auto;
    let (mic_target, mic_note) = match le_mic_target(le.headset_mic.is_on(), le.mic_output.as_deref(), &req.source) {
        Ok(t) => (t, None),
        Err(_) if auto => {
            tracing::info!("LE Audio: auto: the microphone is checked again once an app records");
            (None, None)
        }
        Err(m) => (None, Some(m)),
    };
    if mic_target.is_none() && !auto {
        le.headset_mic = bt_api::HeadsetMic::Off;
    }
    // Auto: the microphone's output as last checked
    let mic_target = std::cell::RefCell::new(mic_target);
    // Auto: an app records, and the microphone's output feeds the stream
    let mut auto_blocked = false;
    // When that output was last looked up while it fed the stream
    let mut auto_checked: Option<Instant> = None;
    let mut mic_note = mic_note;
    let le_debug = debug();
    // The requests without and with the microphone, and GMAP's low latency
    // (also for the LC3 choice changed while it streams)
    let requests = |le: &LeRequest| -> (LeStreamRequest, LeStreamRequest, Option<LeStreamRequest>, bool) {
        let (mut request, low_latency) = stream_request(le);
        // With the microphone: the headphones' own preset for it
        let (mut call_request, _) =
            stream_request(&LeRequest { preferred_preset: le.preferred_call_preset.clone(), ..le.clone() });
        call_request.conversational = true;
        call_request.duplex_sinks = profile_game_duplex(le);
        // The microphone's earbud: a setting of developer mode, Auto outside it
        if !inner.developer() {
            request.source_side = le_audio::plan::MicSide::Auto;
            call_request.source_side = le_audio::plan::MicSide::Auto;
        }
        // The headphones' own presets (their profile) win over the ones every
        // device takes (the LC3 cards' Developer tab)
        apply_debug(
            &mut request,
            &device_first(&le_debug, le.preferred_preset.as_ref(), le.preferred_mic_preset.as_ref()),
        );
        apply_debug(
            &mut call_request,
            &device_first(&le_debug, le.preferred_call_preset.as_ref(), le.preferred_mic_preset.as_ref()),
        );
        // Game Mode with its microphone (developer test, game_codec.json):
        // Game Mode stays the sinks' preset next to the microphone. The
        // planner tries it before the microphone's presets only where the
        // table has its microphone; a group without Game Mode gets the usual
        // LC3 stream with the microphone (the sinks following it)
        if bt_api::tuning::game_mic().is_some()
            && request.preset_order.first().is_some_and(|p| p == le_audio::presets::GAME)
        {
            call_request.preset_order.retain(|p| p != le_audio::presets::GAME);
            call_request.preset_order.insert(0, le_audio::presets::GAME.into());
        }
        // A media preset from the LC3 cards' Developer tab is taken as it is
        let low_latency = low_latency && le_debug.media_preset.is_empty();
        (request, call_request, automatic_call_request(le, &le_debug), low_latency)
    };
    let (request, call_request, auto_call_request, low_latency) = requests(&le);
    // Auto: the microphone only while an app records from its output (the
    // classic stream's watcher), the stream set up again on the same links
    let mut auto_watch = (le.headset_mic == bt_api::HeadsetMic::Auto).then(crate::voice::AutoWatch::default);
    if let Some(w) = auto_watch.as_mut() {
        w.set_ignore(le.mic_auto_ignore.clone());
    }
    let mut auto_mic = LeAutoMic::default();
    let waker = {
        let inner = Arc::downgrade(inner);
        crate::voice::Waker::new(move || {
            if let Some(i) = inner.upgrade() {
                i.wake_tick();
            }
        })
    };
    if le_debug != LeDebug::default() {
        tracing::info!("LE Audio: developer settings: {le_debug:?}");
    }
    tracing::debug!("le stream: stream request {request:?}, low latency {low_latency}");
    tracing::debug!("le stream: with the microphone {call_request:?}");
    // A stream with the sinks apart from the microphone (the Game context
    // next to a 16 kHz microphone) failed: the usual configuration from
    // then on, where the sinks follow the microphone
    let duplex_refused = std::cell::Cell::new(false);
    // The vendor Game Mode duplex the planner streams on its own (game_48
    // with game_mic) failed or stayed silent: the LC3 game duplex from then
    // on, before the microphone is given up (apart from duplex_refused, which
    // would also turn off the LC3 duplex sinks)
    let vendor_duplex_refused = std::cell::Cell::new(false);
    // A stream over two CIS to one device failed: one CIS from then on
    // (two CIS to a WH-CH530 on a Realtek adapter: 0x3E, then the link
    // went)
    let one_cis = std::cell::Cell::new(false);
    // A stream with the microphone failed with the profile's presets for
    // it: the automatic ones from then on (an EchoBeatz on an Intel
    // adapter: 48_5_1 + 32_1_1 over 2 CIS, Create CIS 0x0D with either
    // context, where 32_2_2 + 32_2_2 streams)
    let profile_refused = std::cell::Cell::new(false);
    // A stream with LC3 LL's 7.5 ms presets first failed (headphones
    // without a GMAP role, issue #828): 48_6_1 first from then on
    let short_frames_refused = std::cell::Cell::new(false);
    // The stream that plays has the Game context next to the microphone
    // (duplex sinks planned): watched for a silent microphone
    let duplex_live = std::cell::Cell::new(false);
    // Without and with the microphone, and with it without the profile's
    // presets (None: it has none): another LC3 choice while it streams
    // replaces them
    let asks = std::cell::RefCell::new((request, call_request, auto_call_request));
    // The request without or with the microphone
    let ask = |mic: bool| -> LeStreamRequest {
        let asks = asks.borrow();
        let automatic = asks.2.as_ref().filter(|_| mic && profile_refused.get());
        let mut r = automatic.cloned().unwrap_or_else(|| if mic { asks.1.clone() } else { asks.0.clone() });
        r.conversational = mic;
        r.duplex_refused = duplex_refused.get();
        r.vendor_duplex_refused = vendor_duplex_refused.get();
        r.one_cis_per_device = one_cis.get();
        r.short_frames_refused = short_frames_refused.get();
        r
    };
    // The duplex the stream start just failed with is refused from now on:
    // the vendor one steps aside for the LC3 game duplex, the LC3 one for the
    // usual configuration. False when neither failed, or it was refused
    // already (another try would be the same).
    let refuse_failed_duplex = || {
        refuse_duplex(host.le_vendor_duplex_failed(), host.le_duplex_failed(), &vendor_duplex_refused, &duplex_refused)
    };
    host.le_set_low_latency(low_latency);
    let mut devices = vec![req.device];
    devices.extend(le.extra_devices.iter().copied());
    tracing::debug!("le stream: devices {:?}", devices.iter().map(bt_api::addr_str).collect::<Vec<_>>());

    // Connect (the address type comes from the advertisement) and stream.
    // A stream with the microphone the headphones refuse plays without it
    // (issue #86: the microphone kept LE Audio from connecting at all), and
    // so do the reconnects after it.
    let mic_refused = std::cell::Cell::new(false);
    // The stream has (or asks for) the microphone now: On always, Auto while
    // an app records
    let mic_live = std::cell::Cell::new(asks.borrow().0.conversational);
    // `skip`: members of the set on their way off, left out (they join later)
    let connect_and_stream = |how: SetUp, skip: &[[u8; 6]]| -> Result<LeStreamStarted, Msg> {
        // The trim set by ear is this device's over LE Audio: another one's,
        // or a classic stream's, ends here
        crate::matrix_mix::enter_tws_mode(crate::matrix_mix::TwsMode::Le, req.device);
        // Earbuds that connect again start out of step anew. How loud each
        // plays, and Mono, stay
        if how != SetUp::First {
            pipeline::le::set_channel_shift(0);
        }
        // (a rejoin keeps the status "earbud back" its caller shows)
        if how != SetUp::Rejoin {
            inner.notify(StreamState::Connecting, Msg::new("status.connecting_device"));
        }
        let t = Instant::now();
        let others = other_set_members(inner, &*host, req.device, &devices);
        host.le_set_member_wait(match skip {
            [] => member_wait(inner.auto_reconnect(), devices.len() + others.len(), how),
            _ => Some(Duration::ZERO),
        });
        let ids = connect_devices(&*host, &devices, &others, skip, &req.device_name, &stopped)?;
        if how == SetUp::First {
            // Its classic side too when an LE pairing gave its key and it is
            // not listed yet (nothing to do once it is)
            inner.add_classic_side(req.device, &req.device_name);
        }
        tracing::debug!("le stream: connected {ids:?} in {} ms, starting the stream", t.elapsed().as_millis());
        let t = Instant::now();
        let mut asked = ask(mic_live.get() && !mic_refused.get());
        let mut ids = ids;
        let mut r = host.le_start_stream(ids.clone(), asked.clone(), &le_silence_set);
        // On a new link: right after the refused CIS, EarFun earbuds left
        // ASE 2 in Enabling on the same link, while a fresh connection
        // streamed every time (issue #86). Developer > Stream > LE Audio can keep the
        // link, to compare.
        let new_link = |ids: Vec<LeDeviceId>| -> Result<Vec<LeDeviceId>, Msg> {
            if le_debug.retry_same_link {
                return Ok(ids);
            }
            host.le_disconnect_all();
            connect_devices(&*host, &devices, &others, skip, &req.device_name, &stopped)
        };
        // The Game context next to the microphone failed: the microphone
        // stays, with the usual configuration (issue #743)
        // (twice at most: the vendor duplex, then the LC3 one, #799)
        while let Err(e) = &r
            && how != SetUp::Rejoin
            && !stopped()
            && refuse_failed_duplex()
        {
            tracing::warn!("LE Audio: {}", duplex_failed_line(e));
            host.le_stop_stream();
            asked = ask(true);
            ids = new_link(ids)?;
            r = host.le_start_stream(ids.clone(), asked.clone(), &le_silence_set);
        }
        // Two CIS to one device failed: a preset that fits one
        if let Err(e) = &r
            && host.le_split_failed()
            && how != SetUp::Rejoin
            && !stopped()
        {
            tracing::warn!("LE Audio: {}", split_failed_line(e));
            host.le_stop_stream();
            one_cis.set(true);
            asked = ask(asked.conversational);
            ids = new_link(ids)?;
            r = host.le_start_stream(ids.clone(), asked.clone(), &le_silence_set);
        }
        // LC3 LL's 7.5 ms presets failed (after one CIS was tried, where
        // that was the cause): 10 ms frames first
        if let Err(e) = &r
            && host.le_short_frames_failed()
            && how != SetUp::Rejoin
            && !stopped()
        {
            tracing::warn!("LE Audio: {}", short_frames_failed_line(e));
            host.le_stop_stream();
            short_frames_refused.set(true);
            asked = ask(asked.conversational);
            ids = new_link(ids)?;
            r = host.le_start_stream(ids.clone(), asked.clone(), &le_silence_set);
        }
        // The profile's presets next to the microphone failed: the
        // automatic ones, before the microphone is given up
        if let Err(e) = &r
            && asked.conversational
            && !profile_refused.get()
            && asks.borrow().2.is_some()
            && how != SetUp::Rejoin
            && !stopped()
        {
            tracing::warn!("LE Audio: {}", profile_presets_failed_line(e));
            host.le_stop_stream();
            profile_refused.set(true);
            asked = ask(true);
            ids = new_link(ids)?;
            r = host.le_start_stream(ids.clone(), asked.clone(), &le_silence_set);
        }
        if let Err(e) = &r
            && asked.conversational
            && how != SetUp::Rejoin
            && !stopped()
        {
            tracing::warn!("LE Audio: the stream with the microphone failed ({e}): trying without it");
            host.le_stop_stream();
            mic_refused.set(true);
            asked = ask(false);
            ids = new_link(ids)?;
            r = host.le_start_stream(ids, asked.clone(), &le_silence_set);
        }
        duplex_live
            .set(r.as_ref().is_ok_and(|s| asked.planned_duplex(&s.status.plan) || s.status.plan.is_vendor_duplex()));
        let r = r.map_err(|e| {
            tracing::debug!("le stream: start failed after {} ms: {e}", t.elapsed().as_millis());
            host.le_stop_stream();
            Msg::with("error.le_audio_stream", &[&e])
        });
        if let Ok(s) = &r {
            tracing::debug!(
                "le stream: started in {} ms: preset {}, {} CIS, {} device(s)",
                t.elapsed().as_millis(),
                s.status.plan.preset.name,
                s.status.plan.cis.len(),
                s.status.devices.len()
            );
        }
        r
    };
    // The stream to devices connected still (those that played before a
    // member back failed to join, or all of it again): nothing is looked
    // for or connected
    let stream_to = |ids: Vec<LeDeviceId>| -> Result<LeStreamStarted, Msg> {
        host.le_set_member_wait(Some(Duration::ZERO));
        let mut asked = ask(mic_live.get() && !mic_refused.get());
        let mut r = host.le_start_stream(ids.clone(), asked.clone(), &le_silence_set);
        // (on the same links, as everything here)
        while let Err(e) = &r
            && !stopped()
            && refuse_failed_duplex()
        {
            tracing::warn!("LE Audio: {}", duplex_failed_line(e));
            host.le_stop_stream();
            asked = ask(true);
            r = host.le_start_stream(ids.clone(), asked.clone(), &le_silence_set);
        }
        if let Err(e) = &r
            && host.le_short_frames_failed()
            && !stopped()
        {
            tracing::warn!("LE Audio: {}", short_frames_failed_line(e));
            host.le_stop_stream();
            short_frames_refused.set(true);
            asked = ask(asked.conversational);
            r = host.le_start_stream(ids.clone(), asked.clone(), &le_silence_set);
        }
        if let Err(e) = &r
            && asked.conversational
            && !profile_refused.get()
            && asks.borrow().2.is_some()
            && !stopped()
        {
            tracing::warn!("LE Audio: {}", profile_presets_failed_line(e));
            host.le_stop_stream();
            profile_refused.set(true);
            asked = ask(true);
            r = host.le_start_stream(ids, asked.clone(), &le_silence_set);
        }
        duplex_live
            .set(r.as_ref().is_ok_and(|s| asked.planned_duplex(&s.status.plan) || s.status.plan.is_vendor_duplex()));
        r.map_err(|e| {
            host.le_stop_stream();
            Msg::with("error.le_audio_stream", &[&e])
        })
    };
    // Where the microphone of a stream set up goes: none while the stream
    // has none
    let mic_now = || mic_target.borrow().clone().filter(|_| mic_live.get() && !mic_refused.get());
    if wait_first {
        let mut members = devices.clone();
        members.extend(other_set_members(inner, &*host, req.device, &devices));
        match wait_for_device(inner, &*host, req.device, &members) {
            LeWait::Back(_) => {
                tracing::info!("the headphones are back, resuming");
                inner.notify(StreamState::Connecting, Msg::new("status.device_back"));
            }
            LeWait::RestartStack => {
                if inner.power.suspending() {
                    inner.shutdown_host_for_sleep();
                    if !inner.wait_for_resume() {
                        return false;
                    }
                } else {
                    inner.shutdown_host();
                }
                return !stopped() && inner.reconnects(req.device);
            }
            LeWait::Ended => return false,
        }
    }
    let mut started = match connect_and_stream(SetUp::First, &[]) {
        Ok(s) => s,
        Err(m) => {
            // Its services read, and no Audio Stream Control Service: not
            // an LE Audio device (a classic headset's LE side for its app,
            // saved as one): that side is removed; both modes go on with
            // the classic side. One that streamed before is kept.
            let le_devices = host.le_devices();
            if drop_le_side(&le_devices, req.device, &addr, &crate::devices::load_le_presets(inner.config_dir())) {
                tracing::info!("LE Audio: {addr} has no LE Audio service; its LE Audio side is removed");
                if let Err(e) = crate::devices::remove_le(inner.config_dir(), &addr) {
                    tracing::warn!("LE Audio: removing the LE Audio side: {e}");
                }
            } else if no_le_audio(&le_devices, req.device) {
                tracing::info!(
                    "LE Audio: {addr} showed no LE Audio service this time, but it streamed before: its LE Audio side is kept"
                );
            }
            host.le_disconnect_all();
            if stopped() {
                ready();
            } else {
                inner.notify(StreamState::Error, m);
            }
            return false;
        }
    };
    if mic_refused.get() {
        mic_note = Some(Msg::new("status.headset_mic_failed"));
    }

    // Audio at the LC3 rate
    // The source: another one chosen while it streams (measure.play,
    // the profile's source changed) replaces the capture only
    let mut source = req.source.clone();
    let mut default_guard = DefaultDeviceGuard::of(&source);
    // Restored while the headphones are off: switched again when they are back
    let mut switch_default_again = false;
    // The TWS matrix mixer (developer mode), when turned on: from the
    // stream's start on, its cells followed while it runs
    crate::matrix_mix::set_tws_in_force(inner.tws_mixer());
    let tws_mix = crate::matrix_mix::tws_for_stream(inner.config_dir());
    let mut audio = match LeAudioPath::start(
        &source,
        &started,
        host.stats().clone(),
        LeAudioTo::Device,
        tws_mix.clone(),
        None,
        Some(crate::le_channels::handle()),
    ) {
        Ok(a) => Some(a),
        Err(e) => {
            tracing::error!("LE Audio: audio capture: {e}");
            host.le_stop_stream();
            host.le_disconnect_all();
            drop(default_guard);
            inner.notify(StreamState::Error, Msg::new("error.wasapi_init"));
            return false;
        }
    };
    // The headset microphone (a conversational stream)
    let mut mic_streams = 1;
    let mut mic = open_mic(inner, &mut started, mic_now().as_ref(), mic_streams, &mut mic_note);

    let report =
        |started: &LeStreamStarted, audio: Option<&LeAudioPath>, note: Option<&Msg>, source: &SourceRequest| {
            // Which earbuds of a set play (a member may be left out: not found,
            // or its link went down)
            inner.notify(StreamState::Streaming, note.cloned().unwrap_or_else(|| set_status(&*host, started, &[], 0)));
            let details = LeStreamDetails::of(started);
            let (sinks, mics) = host.le_supported_presets();
            crate::devices::keep_le_presets(inner.config_dir(), &addr, sinks, mics);
            let plan = &started.status.plan;
            let channels = plan.channel_count() as u32;
            let rate = plan.preset.sampling_hz;
            let format = audio.map(LeAudioPath::format);
            // What the TWS mixer shows of the capture
            if let (Some(_), Some(a)) = (&tws_mix, audio) {
                crate::matrix_mix::set_live(
                    crate::matrix_mix::Target::Tws,
                    Some(crate::matrix_mix::Live {
                        channels: usize::from(a.format().channels),
                        mask: a.channel_mask(),
                        rear: false,
                        sub: ipc::AuracastSub::None,
                    }),
                );
            }
            inner.set_le_stream(Some(details));
            inner.mic_rates(plan.source.as_ref().map(|s| s.rates.clone()).unwrap_or_default());
            inner.stream_info(StreamInfo {
                codec: codec_name(plan),
                bitrate_kbps: plan.sink_kbps(),
                sample_rate: rate,
                channels,
                bits: 0,
                source_sample_rate: format.map_or(rate, |f| f.sample_rate),
                source_channels: format.map_or(2, |f| f.channels as u32),
                source_bits: format.map_or(16, |f| (f.sample_format.bytes_per_sample() * 8) as u32),
                requested_codec: None,
                requested_in_use: false,
                abr: false,
                bitrate_capped: false,
                hi_res_set: false,
                low_latency: false,
                source: source.info(),
                details: None,
            });
            tracing::info!("LE Audio streaming: {}", started.status.summary);
        };
    report(&started, audio.as_ref(), mic_note.as_ref(), &source);
    // The set first: the other earbud is never saved as a device of its own
    inner.learn_le_set(&*host, &req.device, &started.status.devices, le.extra_devices.is_empty());
    inner.save_le_device(&addr, &req.device_name);
    // Saved under a private address before its first pairing: under its
    // identity from now on, one device with its classic side (issue #827)
    inner.learn_le_identity(&*host, &req.device, &started.status.devices);
    inner.start_sony_le(host.clone());
    let _earbuds = crate::stream::EarbudsMark(inner);
    inner.earbuds_le_playing(&started.status.devices, true);

    // Windows volume <-> headset volume through the VCP module
    let mut sync_volume = source != SourceRequest::TestTone && req.volume_sync != VolumeSync::Off;
    let mut volume = crate::volume_sync::EndpointChoice::for_stream(&req.volume_sync, &source)
        .map(crate::volume_sync::VolumeSyncer::new);
    let mut limit = crate::volume_limit::Guard::default();
    let mut mutes_output = req.mutes_output(&source);
    let mut output_mute = OutputMute::new();
    output_mute.tick(mutes_output);

    let mut lost_for_good = false;
    let mut restart_while_waiting = false;
    let mut discontinuities = DiscontinuityLog::default();
    let mut driver_health = crate::health::LeDriverHealth::start();
    // The headset volume (VCP) for the volume slider (issue #86: disabled
    // while LE Audio streamed), as AVRCP's reports are for classic devices
    let mut shown_volume = None;
    // CIS of the stream that get no SDU through while the others play (an
    // earbud whose controller queue never empties)
    let mut shown_stalled = 0;
    // Devices of the stream that went away while the others play on (an
    // earbud put in its case), and when to look for the missing ones
    let mut shown_dropped = 0;
    let mut rejoin = Rejoin::new(Instant::now());
    let mut joining: Option<Joining> = None;
    // The stream was lost (while a member back was connected: handled once
    // that ended), and whether the status says so
    let mut lost = false;
    let mut shown_lost = false;
    // The last earbud that streamed ended its ASE and was let go
    let mut let_go = false;
    // The set members that left the stream, and when
    let mut left: Vec<([u8; 6], Instant)> = Vec::new();
    // When the stream started, whether it is to be set up again (a CIS got
    // no audio through from the start) and whether it just was
    let mut stream_at = Instant::now();
    let mut rebuild = false;
    let mut rebuilt = false;
    let mut recovery = LossRecovery::default();
    let mut restarts = RestartBackoff::default();
    // The set-up asked for is the one after heavy loss
    let mut recovering = false;
    // Another LC3 choice waits to be set up on the same links
    let mut codec_switch = false;
    'session: while !stopped() {
        inner.wait_tick(Duration::from_millis(200));
        if stopped() {
            break;
        }
        default_guard.tick();
        if let Some(next) = inner.take_source_change() {
            // Only the capture changes: the CIS and the encoder (at the LC3
            // rate) go on. The test tone again: a new test signal chosen.
            tracing::info!("LE Audio: source {source} -> {next}");
            default_guard.follow(&next);
            if let Some(a) = audio.take() {
                a.stop();
                let start = |s: &SourceRequest| {
                    LeAudioPath::start(
                        s,
                        &started,
                        host.stats().clone(),
                        LeAudioTo::Device,
                        tws_mix.clone(),
                        None,
                        Some(crate::le_channels::handle()),
                    )
                };
                match start(&next) {
                    Ok(a) => {
                        audio = Some(a);
                        source = next;
                    }
                    Err(e) => {
                        tracing::error!("LE Audio: audio capture of the new source: {e}");
                        default_guard.follow(&source);
                        match start(&source) {
                            Ok(a) => {
                                audio = Some(a);
                                // The request says the new source: back to this one
                                inner.keep_source(source.clone());
                            }
                            Err(e) => {
                                tracing::error!("LE Audio: audio capture of the old source again: {e}");
                                inner.notify(StreamState::Error, Msg::new("error.wasapi_init"));
                                lost_for_good = true;
                                break;
                            }
                        }
                    }
                }
            } else {
                // Set up again meanwhile: the capture starts with it
                source = next;
            }
            sync_volume = source != SourceRequest::TestTone && req.volume_sync != VolumeSync::Off;
            if let Some(mut v) = volume.take() {
                v.stop();
            }
            volume = crate::volume_sync::EndpointChoice::for_stream(&req.volume_sync, &source)
                .map(crate::volume_sync::VolumeSyncer::new);
            mutes_output = req.mutes_output(&source);
            // The window shows the new source and its format (and the TWS
            // mixer its channels)
            if audio.is_some() {
                report(&started, audio.as_ref(), mic_note.as_ref(), &source);
            }
        }
        // The flag after the count: a stream lost ends its sending, which
        // looks like no stalled CIS and is no reason to say "Connected". The
        // devices after the flag: the one that ended the stream is in there.
        let stats = host.le_stream_stats();
        let stalled = stats.cis_stalled;
        lost |= host.le_stream_lost();
        let dropped = host.le_stream_dropped();
        if stalled != shown_stalled && !lost {
            shown_stalled = stalled;
            if stalled > 0 && !rebuilt && stream_at.elapsed() < STALLED_START && inner.auto_reconnect() {
                // Seen with several earbuds and headphones; the next set-up
                // mostly worked
                tracing::warn!(
                    "LE Audio: {stalled} CIS got no audio through from the start, setting the stream up again"
                );
                rebuild = true;
            } else if stalled > 0 {
                tracing::warn!("LE Audio: {stalled} CIS get no audio through, the others play on");
                inner.notify(StreamState::Streaming, set_status(&*host, &started, &dropped, stalled));
            } else {
                tracing::info!("LE Audio: every CIS gets audio through again");
                rebuild = false;
                recovering = false;
                inner.notify(
                    StreamState::Streaming,
                    mic_note.clone().unwrap_or_else(|| set_status(&*host, &started, &dropped, 0)),
                );
            }
        }
        let sinks = started.status.plan.cis.iter().filter(|c| !c.channels.is_empty()).count();
        let recovered = recovery.observe(stats.sets_sent, stats.late_sdus, sinks);
        let resync = sinks == 2 && stats.cis_resync_needed;
        let wait = restarts.wait(Instant::now(), recovered, resync);
        if (recovered || resync) && !lost && stalled == 0 && dropped.is_empty() && joining.is_none() && !codec_switch {
            if inner.auto_reconnect() && wait.is_zero() {
                if resync {
                    tracing::warn!("LE Audio: CIS remain out of step, restarting together");
                } else {
                    tracing::warn!("LE Audio: delivery recovered after heavy loss, restarting the CIS together");
                }
                restarts.restarted(Instant::now(), resync);
                rebuild = true;
                recovering = true;
            } else if resync && !std::mem::replace(&mut restarts.held, true) {
                if inner.auto_reconnect() {
                    tracing::info!(
                        "LE Audio: CIS remain out of step, next restart in {} s at the earliest",
                        wait.as_secs()
                    );
                } else {
                    tracing::info!("LE Audio: CIS remain out of step, not restarted: automatic reconnection is off");
                }
            }
        }
        if let Some(v) = volume.as_mut() {
            v.tick(sync_volume, &crate::volume_sync::LeHeadphones(&*host));
        }
        if let Some(level) = limit.check(host.le_remote_volume()) {
            host.le_request_volume(level);
        }
        if let Some(level) = host.le_remote_volume().filter(|&l| Some(l) != shown_volume) {
            shown_volume = Some(level);
            inner.send_event(crate::service::ServiceEvent::Volume(level));
        }
        output_mute.tick(mutes_output);
        discontinuities.tick(audio.as_ref().map_or(0, LeAudioPath::discontinuities));
        inner.set_mic_render_stats(mic.as_ref().and_then(LeMicPath::render_stats));
        driver_health.tick();
        if let Some(why) = mic.as_ref().and_then(LeMicPath::ended) {
            // The stream goes on without it until it is set up again
            tracing::warn!("LE Audio: the microphone output ended ({why}), streaming without it");
            stop_mic(inner, &mut mic);
            mic_note = Some(Msg::new("status.headset_mic_output_failed"));
            inner.notify(StreamState::Streaming, Msg::new("status.headset_mic_output_failed"));
        }
        // The Game context next to the microphone, and the microphone
        // delivers nothing: set up again the usual way, once
        if duplex_live.get() && !lost && mic.as_ref().is_some_and(|m| game_mic_silent(&m.stats())) {
            tracing::warn!(
                "LE Audio: no microphone frame decoded with the Game context next to it: setting the stream up again the usual way"
            );
            duplex_live.set(false);
            // The vendor Game Mode duplex stayed silent: step aside from it and
            // try the LC3 game duplex; the LC3 duplex sinks are turned off
            if started.status.plan.is_vendor_duplex() {
                vendor_duplex_refused.set(true);
            } else {
                duplex_refused.set(true);
            }
            rebuild = true;
        }
        // With none left the stream is lost: the flag may have come after it
        // was read above, for the next time
        let playing = started.status.devices.iter().filter(|d| !dropped.contains(d)).count();
        if dropped.len() != shown_dropped && (lost || playing > 0) {
            shown_dropped = dropped.len();
            tracing::info!("LE Audio: {shown_dropped} device(s) left the stream, {playing} play on");
            // The one left alone plays what its settings say
            if let Some(a) = audio.as_ref() {
                a.set_alone(playing <= 1);
            }
            let known = host.le_devices();
            for d in known.iter().filter(|d| dropped.contains(&d.id)) {
                if !left.iter().any(|(a, _)| *a == d.addr.addr) {
                    left.push((d.addr.addr, Instant::now()));
                }
            }
            // One whose link stayed up (its CIS or ASE ended) is let go: it
            // comes back advertising, as one taken out of its case (not the
            // one being connected again). Headphones that ended the stream
            // keep their link.
            let joins = |a: &[u8; 6]| joining.as_ref().is_some_and(|j| j.missing.contains(a));
            let in_set =
                !lost || devices.len() > 1 || !other_set_members(inner, &*host, req.device, &devices).is_empty();
            for d in known.iter().filter(|d| in_set && d.connected && dropped.contains(&d.id) && !joins(&d.addr.addr)) {
                tracing::info!("LE Audio: disconnecting {}, it left the stream", d.addr);
                host.le_disconnect(d.id);
                let_go |= lost;
            }
            if !lost {
                inner.notify(StreamState::Streaming, set_status(&*host, &started, &dropped, stalled));
            }
            rejoin.look_soon(Instant::now());
        }
        let joined = if let Some(j) = joining.take_if(|j| j.thread.is_finished()) {
            Some(j)
        } else if joining.is_some() {
            if lost && !shown_lost {
                // The member may still bring the sound back: waited for, but
                // not without a word (it took 9.5 s on a WF-1000XM6)
                shown_lost = true;
                tracing::warn!("LE Audio stream lost while the missing member is looked for or connected");
                inner.notify(StreamState::Reconnecting, Msg::new("status.connection_lost"));
            }
            continue;
        } else {
            None
        };
        let mut member_back = false;
        if joined.is_none()
            && !lost
            && inner.auto_reconnect()
            && (shown_dropped > 0 || host.le_set_members_missing() > 0)
            && !rebuild
            && rejoin.due(Instant::now())
        {
            // The other earbud out of its case again is connected while the
            // one there plays on (a failed connection costs it nothing),
            // then the stream is set up again with both (a short gap on the
            // one that played)
            let missing = missing_members(inner, &*host, req.device, &devices, &started, &dropped);
            rejoin.looked(Instant::now(), false);
            // One connected already does not advertise: no scan finds it, the
            // stream is set up with it (a failure lets it go)
            let linked: Vec<String> = host
                .le_devices()
                .iter()
                .filter(|d| d.connected && missing.contains(&d.addr.addr))
                .map(|d| d.addr.to_string())
                .collect();
            if linked.is_empty() {
                joining = Joining::start(inner, &host, missing);
            } else {
                tracing::info!(
                    "LE Audio: {} of the set connected but not in the stream, setting the stream up with it",
                    linked.join(", ")
                );
                member_back = true;
            }
        }
        // The member back, connected
        match joined.map(|j| j.thread.join().unwrap_or(Joined::NotSeen)) {
            None | Some(Joined::NotSeen) => {}
            Some(Joined::Connected) => member_back = true,
            Some(Joined::Failed) => rejoin.restored(Instant::now(), false),
        }
        if stopped() {
            break;
        }
        // Auto: an app started or stopped recording from the microphone's
        // output (not while anything else sets the stream up)
        let mut switch_mic = None;
        if mic_refused.get() {
            auto_watch = None;
        } else if !lost
            && !member_back
            && !rebuild
            && joining.is_none()
            && let Some(w) = auto_watch.as_mut()
        {
            let now = Instant::now();
            let remote = inner.pc_link.remote_mic().wanted();
            w.set_ignore(le.mic_auto_ignore.clone());
            let recording = w.poll(le.mic_output.as_deref(), now, Some(&waker), remote);
            switch_mic = auto_mic.switch(mic_live.get(), recording, now);
            if switch_mic == Some(true) {
                // Where the microphone goes now: an output that feeds the
                // stream keeps it out (looked up at most every
                // AUTO_RECHECK while it does)
                let due = auto_checked.is_none_or(|t: Instant| now.duration_since(t) >= AUTO_RECHECK);
                let checked = if due {
                    auto_checked = Some(now);
                    Some(le_mic_target(true, le.mic_output.as_deref(), &req.source))
                } else {
                    None
                };
                match checked {
                    Some(Ok(t)) => {
                        *mic_target.borrow_mut() = t;
                        auto_blocked = false;
                        auto_checked = None;
                    }
                    Some(Err(m)) => {
                        switch_mic = None;
                        if !std::mem::replace(&mut auto_blocked, true) {
                            tracing::warn!(
                                "LE Audio: auto: an app records, but the microphone output feeds the stream"
                            );
                            inner.notify(StreamState::Streaming, m.clone());
                            mic_note = Some(m);
                        }
                    }
                    None => switch_mic = None,
                }
            } else if !recording && std::mem::take(&mut auto_blocked) {
                // Nobody records any more: the refusal no longer applies
                auto_checked = None;
                mic_note = None;
                inner.notify(StreamState::Streaming, set_status(&*host, &started, &[], 0));
            }
        }
        // Another LC3 choice (LC3 or LC3 LL, a preset) saved while it
        // streams: the requests change now, the streams are set up again on
        // the same links once nothing else does (a reconnect meanwhile
        // takes them as they are)
        if let Some(next) = inner.take_le_codec_change() {
            tracing::info!(
                "LE Audio: another LC3 choice: low latency {} -> {}, preset {:?} -> {:?}",
                le.low_latency,
                next.low_latency,
                le.preferred_preset,
                next.preferred_preset
            );
            take_codec_choice(&mut le, &next);
            let (request, call_request, auto_call_request, low_latency) = requests(&le);
            tracing::debug!("le stream: stream request {request:?}, low latency {low_latency}");
            *asks.borrow_mut() = (request, call_request, auto_call_request);
            duplex_refused.set(false);
            vendor_duplex_refused.set(false);
            profile_refused.set(false);
            host.le_set_low_latency(low_latency);
            codec_switch = true;
        }
        let switch_codec = codec_switch && !lost && !member_back && !rebuild && joining.is_none();
        if !lost && !member_back && !rebuild && switch_mic.is_none() && !switch_codec {
            continue;
        }

        // Set up again with a member back, as it was (a CIS that got no audio
        // through from the start), with the microphone added or removed
        // (Auto, on the same links) or with another LC3 choice (on the same
        // links too)
        if member_back || switch_mic.is_some() || switch_codec || (rebuild && !lost) {
            rebuild = false;
            codec_switch = false;
            if switch_codec {
                tracing::info!("LE Audio: setting the stream up again with the LC3 choice saved");
            }
            // The microphone and the LC3 choice switch without a status:
            // the stream stays Streaming, as for a short gap
            if let Some(on) = switch_mic {
                tracing::info!(
                    "LE Audio: auto: setting the stream up again {} the microphone",
                    if on { "with" } else { "without" }
                );
                mic_live.set(on);
            } else if !switch_codec {
                inner.notify(
                    StreamState::Connecting,
                    Msg::new(if member_back { "status.le_set_member_back" } else { "status.connecting_device" }),
                );
            }
            if let Some(a) = audio.take() {
                a.stop();
            }
            // Those that play now: what a failure falls back to
            let gone = host.le_stream_dropped();
            let played: Vec<LeDeviceId> =
                started.status.devices.iter().copied().filter(|d| !gone.contains(d)).collect();
            host.le_stop_stream();
            stop_mic(inner, &mut mic);
            // A stall right after a microphone switch may set it up again once
            // So may one after heavy loss: the stream played until now,
            // and must not be left with a CIS that gets no audio through
            rebuilt = !member_back && switch_mic.is_none() && !switch_codec && !recovering;
            recovering = false;
            let again = match (member_back, lost) {
                (true, false) => connect_and_stream(SetUp::Rejoin, &[]),
                // Nothing plays meanwhile
                (true, true) => connect_and_stream(SetUp::Reconnect, &[]),
                (false, _) => stream_to(played.clone()),
            };
            let set_up = match again {
                Ok(s) => {
                    tracing::info!("LE Audio stream set up again: {}", s.status.summary);
                    Some(s)
                }
                Err(_) if stopped() => break,
                Err(m) => {
                    tracing::warn!("LE Audio: setting the stream up again failed: {}", m.english());
                    // Auto's microphone refused: the stream goes on without
                    // it, and Auto stops asking for this session (no loop of
                    // set-ups)
                    if switch_mic == Some(true) {
                        tracing::warn!("LE Audio: auto: the stream with the microphone failed, going on without it");
                        mic_refused.set(true);
                        mic_note = Some(Msg::new("status.headset_mic_failed"));
                    }
                    // Back to the one that played; the member that failed is
                    // let go (it comes back advertising). Where the one that
                    // played went (the earbuds were swapped), the member back
                    // plays alone.
                    let linked: Vec<LeDeviceId> =
                        host.le_devices().into_iter().filter(|d| d.connected).map(|d| d.id).collect();
                    let keep = fall_back_to(&played, &linked);
                    for &id in linked.iter().filter(|id| !keep.contains(id)) {
                        host.le_disconnect(id);
                    }
                    if keep.is_empty() {
                        tracing::warn!("LE Audio: no earbud of the stream is connected any more");
                        None
                    } else {
                        tracing::info!("LE Audio: setting the stream up with {keep:?} only (played: {played:?})");
                        match stream_to(keep) {
                            Ok(s) => {
                                tracing::info!("LE Audio: the stream plays on one earbud: {}", s.status.summary);
                                Some(s)
                            }
                            Err(_) if stopped() => break,
                            Err(m) => {
                                // As a stream lost: the reconnect attempts below
                                tracing::warn!("LE Audio: the stream on one earbud failed too: {}", m.english());
                                None
                            }
                        }
                    }
                }
            };
            match set_up {
                Some(s) => {
                    started = s;
                    (shown_dropped, shown_stalled) = (0, 0);
                    (lost, shown_lost, let_go) = (false, false, false);
                    left.clear();
                    stream_at = Instant::now();
                    recovery = LossRecovery::default();
                    rejoin.restored(Instant::now(), host.le_set_members_missing() == 0);
                    mic_streams += 1;
                    mic = open_mic(inner, &mut started, mic_now().as_ref(), mic_streams, &mut mic_note);
                    audio = match LeAudioPath::start(
                        &source,
                        &started,
                        host.stats().clone(),
                        LeAudioTo::Device,
                        tws_mix.clone(),
                        None,
                        Some(crate::le_channels::handle()),
                    ) {
                        Ok(a) => Some(a),
                        Err(e) => {
                            tracing::error!("LE Audio: audio capture: {e}");
                            inner.notify(StreamState::Error, Msg::new("error.wasapi_init"));
                            lost_for_good = true;
                            break;
                        }
                    };
                    report(&started, audio.as_ref(), mic_note.as_ref(), &source);
                    inner.earbuds_le_playing(&started.status.devices, false);
                    continue;
                }
                None => rejoin.restored(Instant::now(), false),
            }
        }

        // A device or CIS went away: tear down and set it up again
        tracing::debug!("le stream: lost after {} s of the session", session_start.elapsed().as_secs());
        if !inner.reconnects(req.device) {
            tracing::info!("LE Audio stream lost: reconnecting is off, the session ends");
            // Not connected again by a Bluetooth restart either
            inner.waiting_for_device();
            inner.done_waiting_for_device(false);
            inner.hold_default_for_disconnect(default_guard.take_for_disconnect());
            inner.notify(StreamState::Idle, Msg::new("status.device_off"));
            lost_for_good = true;
            break;
        }
        // Either earbud of a set may be the one the session connected
        let mut members = devices.clone();
        members.extend(other_set_members(inner, &*host, req.device, &devices));
        let playing: Vec<LeDeviceId> = started.status.devices.clone();
        for d in host.le_devices().iter().filter(|d| playing.contains(&d.id)) {
            if !left.iter().any(|(a, _)| *a == d.addr.addr) {
                left.push((d.addr.addr, Instant::now()));
            }
        }
        // The last earbud let go: as one that ended its link itself
        let mut off = (let_go && !host.le_devices().iter().any(|d| d.connected && members.contains(&d.addr.addr)))
            || device_turned_off(inner, &*host, &members);
        if !off {
            tracing::warn!("LE Audio stream lost, reconnecting");
            if !shown_lost {
                inner.notify(StreamState::Reconnecting, Msg::new("status.connection_lost"));
            }
        }
        if let Some(a) = audio.take() {
            a.stop();
        }
        host.le_stop_stream();
        stop_mic(inner, &mut mic);
        let mut lost_state = StreamState::Reconnecting;
        let mut first_wait = RECONNECT_WAIT;
        // Another earbud of the set may be out already (they were swapped):
        // the sound goes to it at once
        let others: Vec<[u8; 6]> = members.iter().copied().filter(|a| !just_left(&left, a)).collect();
        let mut swapped = off && !others.is_empty() && host.le_find_any(&others, SWAP_FIND).is_some();
        if stopped() {
            break;
        }
        // Those on their way off are not the ones to connect
        let just_gone = || -> Vec<[u8; 6]> { members.iter().copied().filter(|a| just_left(&left, a)).collect() };
        let mut skip: Vec<[u8; 6]> = Vec::new();
        let mut restored = None;
        // A device whose radio stopped answering over LE is reset over
        // classic after RELINK_NO_ANSWER_THRESHOLD failures in a row, then
        // the LE retries go on; at most RELINK_CLASSIC_MAX_KICKS times in
        // this reconnect episode. Only when `le_relink_via_classic` is on and
        // the device has a classic link key (`classic_instead`).
        let mut no_answer_in_a_row = 0u32;
        let mut classic_kicks = 0u32;
        loop {
            if swapped {
                tracing::info!("LE Audio: the other earbud is there, going on with it");
                first_wait = Duration::ZERO;
                lost_state = StreamState::Connecting;
                skip = just_gone();
            } else if off {
                // As the A2DP stream: nothing to retry until they advertise again
                tracing::info!("the headphones were turned off or disconnected themselves");
                // Windows plays through the device before meanwhile (#132)
                if let Some(hold) = default_guard.take_for_disconnect() {
                    inner.hold_default_for_disconnect(Some(hold));
                    switch_default_again = true;
                }
                inner.notify(StreamState::Idle, Msg::new("status.device_off"));
                output_mute.tick(false);
                let back = match wait_for_device(inner, &*host, req.device, &members) {
                    LeWait::Back(a) => a,
                    LeWait::RestartStack => {
                        restart_while_waiting = true;
                        lost_for_good = true;
                        break 'session;
                    }
                    LeWait::Ended => {
                        lost_for_good = true;
                        break 'session;
                    }
                };
                tracing::info!("the headphones are back, resuming");
                // An earbud of a set that did not just go is no one on its way off
                if members.len() > 1 && !just_left(&left, &back) {
                    first_wait = Duration::ZERO;
                    skip = just_gone();
                }
                lost_state = StreamState::Connecting;
                inner.notify(lost_state, Msg::new("status.device_back"));
            }
            for attempt in 1..=RECONNECT_ATTEMPTS {
                if stopped() {
                    break;
                }
                inner.notify(lost_state, Msg::with("status.reconnect_attempt", &[&attempt, &RECONNECT_ATTEMPTS]));
                let wait = if attempt == 1 { first_wait } else { RECONNECT_WAIT };
                tracing::debug!(
                    "le stream: reconnect attempt {attempt}/{RECONNECT_ATTEMPTS} in {} ms",
                    wait.as_millis()
                );
                let until = Instant::now() + wait;
                while Instant::now() < until && !stopped() {
                    inner.wait_tick(Duration::from_millis(100));
                }
                if stopped() {
                    break;
                }
                match connect_and_stream(SetUp::Reconnect, if attempt == 1 { &skip } else { &[] }) {
                    Ok(s) => {
                        restored = Some(s);
                        break;
                    }
                    Err(m) => {
                        tracing::warn!("LE Audio reconnect attempt {attempt} failed: {}", m.english());
                        // A device that stopped answering over LE is reset
                        // with a brief classic connection, then the LE
                        // retries go on. Fully gated by the setting: with it
                        // off this block does nothing and the reconnect flow
                        // is exactly as before.
                        if inner.relink_via_classic() {
                            if no_answer_failure(&m) {
                                no_answer_in_a_row += 1;
                            } else {
                                no_answer_in_a_row = 0;
                            }
                            if no_answer_in_a_row >= RELINK_NO_ANSWER_THRESHOLD
                                && classic_kicks < RELINK_CLASSIC_MAX_KICKS
                                && !stopped()
                                && classic_instead(inner.config_dir(), &req).is_some()
                            {
                                classic_kick(inner, &*host, req.device, &stopped);
                                classic_kicks += 1;
                                no_answer_in_a_row = 0;
                            }
                        }
                    }
                }
            }
            // Earbuds that went out of range or had power cut without a clean
            // disconnect reason: after the quick attempts fail, release audio
            // and wait for them to advertise again instead of giving up
            if restored.is_none()
                && !off
                && !stopped()
                && inner.reconnects(req.device)
                && !inner.power.suspending()
                && !inner.power.stale()
                && !host.stalled()
            {
                off = true;
                swapped = false;
                first_wait = RECONNECT_WAIT;
                skip.clear();
                if let Some(hold) = default_guard.take_for_disconnect() {
                    inner.hold_default_for_disconnect(Some(hold));
                    switch_default_again = true;
                }
                inner.notify(StreamState::Idle, Msg::new("status.device_unreachable"));
                output_mute.tick(false);
                continue;
            }
            // Earbuds gone again meanwhile (both in their case) are waited for
            // as before
            if restored.is_some()
                || !off
                || members.len() < 2
                || stopped()
                || host.le_find_any(&members, OFF_FIND).is_some()
                || stopped()
            {
                break;
            }
            tracing::info!("LE Audio: the earbuds are off again");
            if let Some(hold) = default_guard.take_for_disconnect() {
                inner.hold_default_for_disconnect(Some(hold));
                switch_default_again = true;
            }
            inner.notify(StreamState::Idle, Msg::new("status.device_off"));
            swapped = false;
            first_wait = RECONNECT_WAIT;
            skip.clear();
        }
        let Some(s) = restored else {
            tracing::debug!("le stream: not restored (stop requested {})", stopped());
            if !stopped() {
                inner.hold_default_for_disconnect(default_guard.take_for_disconnect());
                inner.notify(StreamState::Error, Msg::new("error.reconnect_failed"));
                lost_for_good = true;
            }
            break;
        };
        started = s;
        (shown_dropped, shown_stalled) = (0, 0);
        (lost, shown_lost, let_go) = (false, false, false);
        left.clear();
        stream_at = Instant::now();
        recovery = LossRecovery::default();
        (rebuild, rebuilt, codec_switch) = (false, false, false);
        tracing::info!("LE Audio stream restored: {}", started.status.summary);
        mic_streams += 1;
        mic = open_mic(inner, &mut started, mic_now().as_ref(), mic_streams, &mut mic_note);
        audio = match LeAudioPath::start(
            &source,
            &started,
            host.stats().clone(),
            LeAudioTo::Device,
            tws_mix.clone(),
            None,
            Some(crate::le_channels::handle()),
        ) {
            Ok(a) => Some(a),
            Err(e) => {
                tracing::error!("LE Audio: audio capture: {e}");
                inner.notify(StreamState::Error, Msg::new("error.wasapi_init"));
                lost_for_good = true;
                break;
            }
        };
        if switch_default_again {
            default_guard.follow(&source);
            switch_default_again = false;
        }
        report(&started, audio.as_ref(), mic_note.as_ref(), &source);
        inner.earbuds_le_playing(&started.status.devices, true);
    }

    // Still looking for or connecting a member: the stop cancels that
    if let Some(j) = joining.take() {
        let _ = j.thread.join();
    }
    tracing::info!("LE Audio streaming stopped, cleaning up");
    tracing::debug!(
        "le stream: ended after {} s (stop requested {}, lost for good {lost_for_good}), {}",
        session_start.elapsed().as_secs(),
        stopped(),
        le_stats_line(&host.le_stream_stats())
    );
    driver_health.finish();
    if let Some(a) = audio.take() {
        a.stop();
    }
    crate::matrix_mix::set_live(crate::matrix_mix::Target::Tws, None);
    host.le_stop_stream();
    // After the stream stopped: what arrived until then is decoded
    stop_mic(inner, &mut mic);
    host.le_disconnect_all();
    if let Some(mut v) = volume.take() {
        v.stop();
    }
    drop(output_mute);
    drop(default_guard);
    inner.set_le_stream(None);
    if !lost_for_good {
        ready();
    } else if !inner.reconnects(req.device) {
        // As the A2DP stream: free for the phone the headphones may go to
        inner.shutdown_host();
    } else if restart_while_waiting {
        if inner.power.suspending() {
            inner.shutdown_host_for_sleep();
            if !inner.wait_for_resume() {
                return false;
            }
        } else {
            inner.shutdown_host();
        }
        return !stopped() && inner.reconnects(req.device);
    }
    false
}

/// The microphone of a (re)started stream into `target` (None: not asked
/// for or refused), its status reported. `note` becomes the status message
/// when the output does not open (the stream plays without it), and is
/// cleared when it does.
fn open_mic(
    inner: &Inner,
    started: &mut LeStreamStarted,
    target: Option<&MicTarget>,
    stream: u32,
    note: &mut Option<Msg>,
) -> Option<LeMicPath> {
    let target = target?;
    match start_mic(started, target, stream, inner.mic_dsp.clone(), Some(inner.pc_link.remote_mic())) {
        Ok(Some(m)) => {
            inner.voice_status(Some(m.status()));
            *note = None;
            Some(m)
        }
        Ok(None) => {
            let why = &started.status.plan.source_note;
            tracing::warn!(
                "LE Audio: headset microphone asked for, none in the stream: {}",
                if why.is_empty() { "?" } else { why }
            );
            None
        }
        Err(_) => {
            *note = Some(Msg::new("status.headset_mic_output_failed"));
            None
        }
    }
}

/// Ends the microphone (what arrived is decoded first) and its status
fn stop_mic(inner: &Inner, mic: &mut Option<LeMicPath>) {
    if let Some(m) = mic.take() {
        m.stop();
        inner.voice_status(None);
    }
}

/// The broadcast configuration of a request ([`auracast::broadcast_config`]).
/// Err: why, for the user.
pub fn broadcast_config(le: &LeRequest) -> Result<BroadcastConfig, String> {
    auracast::broadcast_config(le.preset.as_deref(), &le.broadcast.clone().unwrap_or_default())
}

/// Set-ups of a broadcast after its adapter stopped working: a reset or
/// replugged adapter (an nRF5340 DK) is back within a few seconds
const BROADCAST_ATTEMPTS: u32 = 5;
/// error.auracast's reason when the adapter went away under the broadcast
const ADAPTER_LOST: &str = "the adapter stopped working";
/// ... and did not come back for the attempts
const ADAPTER_NOT_BACK: &str = "the adapter stopped working and did not come back";
/// ... when the adapter chosen for Auracast is not there at the start
const AURACAST_ADAPTER_MISSING: &str = "the adapter chosen for Auracast is not connected";

/// How one broadcast on one stack ended
#[derive(Debug)]
enum BroadcastEnd {
    /// Stopped by a request
    Stopped,
    /// It did not start: no stack, no LE, the controller refused the BIGs
    NotStarted(Msg),
    /// It ended for good: the capture failed, or the controller ended it
    Failed(Msg),
    /// The adapter stopped working under it (reset, unplugged, sleep): the
    /// stack is dead, a new one can carry the broadcast again
    AdapterLost,
}

/// The session of a broadcast (Auracast source, developer mode): no device
/// to connect; BTstack up with LE, `le_start_broadcast`, capture into the
/// LE encode thread as for a unicast stream, until stopped. A broadcast the
/// controller ends is an error (error.auracast). One whose adapter stopped
/// working (reset, unplugged) starts again on a new stack, as a lost
/// unicast stream reconnects (when reconnecting is on).
fn run_broadcast(inner: &Arc<Inner>, req: StreamRequest) {
    let le = req.le.clone().unwrap_or_default();
    let stopped = || inner.stop_requested();
    let ready = || inner.notify(StreamState::Idle, Msg::new("status.ready"));
    tracing::info!("Auracast (developer mode): broadcast {}", crate::diag::quoted(&req.device_name));
    tracing::debug!("broadcast: request {:?}", req.redacted());

    if let Some(key) = refusal(inner.le_wanted(), &req.source) {
        tracing::debug!("broadcast: refused ({key})");
        return inner.notify(StreamState::Error, Msg::new(key));
    }
    let mut config = match broadcast_config(&le) {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!("Auracast: {e}");
            return inner.notify(StreamState::Error, Msg::with("error.auracast", &[&e]));
        }
    };

    inner.notify(StreamState::Connecting, Msg::new("status.initializing_btstack"));
    // The Auracast adapter, when one is set, for as long as this session
    // runs (Settings::auracast_adapter_id)
    let _auracast_adapter = inner.broadcast_wanted();
    // Not on the first other adapter found: the Auracast adapter was chosen
    // because that one may not broadcast at all
    if inner.auracast_adapter_missing() {
        tracing::warn!("Auracast: the Auracast adapter is not on WinUSB: the broadcast does not start");
        return inner.notify(StreamState::Error, Msg::with("error.auracast", &[&AURACAST_ADAPTER_MISSING]));
    }
    inner.take_broadcast_change();
    // Maybe its device got another ID since the start was asked for
    let mut source = inner.starting_source(&req);
    let mut end = broadcast_once(inner, &req, &mut config, &mut source);
    loop {
        match end {
            BroadcastEnd::Stopped => return ready(),
            BroadcastEnd::NotStarted(m) | BroadcastEnd::Failed(m) => {
                return if stopped() { ready() } else { inner.notify(StreamState::Error, m) };
            }
            BroadcastEnd::AdapterLost if stopped() => return ready(),
            BroadcastEnd::AdapterLost => {}
        }
        if !inner.auto_reconnect() {
            tracing::info!("Auracast: the adapter stopped working, reconnecting is off: the broadcast ends");
            return inner.notify(StreamState::Error, Msg::with("error.auracast", &[&ADAPTER_LOST]));
        }
        tracing::warn!("Auracast: the adapter stopped working, starting the broadcast again");
        inner.notify(StreamState::Reconnecting, Msg::new("status.connection_lost"));
        let mut attempt = 1;
        end = loop {
            inner.notify(
                StreamState::Reconnecting,
                Msg::with("status.reconnect_attempt", &[&attempt, &BROADCAST_ATTEMPTS]),
            );
            tracing::debug!("broadcast: attempt {attempt}/{BROADCAST_ATTEMPTS} in {} ms", RECONNECT_WAIT.as_millis());
            let until = Instant::now() + RECONNECT_WAIT;
            while Instant::now() < until && !stopped() {
                inner.wait_tick(Duration::from_millis(100));
            }
            if stopped() {
                break BroadcastEnd::Stopped;
            }
            if inner.power.suspending() {
                // The next round waits through the sleep
                tracing::debug!("broadcast: going to sleep, attempt {attempt} not counted");
                continue;
            }
            // A reset or replugged adapter takes a moment to come back: the
            // stack would open the first other one found meanwhile
            if !inner.wanted_adapter_present() {
                tracing::warn!("Auracast: attempt {attempt}/{BROADCAST_ATTEMPTS}: the adapter is not back yet");
                if attempt == BROADCAST_ATTEMPTS {
                    break BroadcastEnd::Failed(Msg::with("error.auracast", &[&ADAPTER_NOT_BACK]));
                }
                attempt += 1;
                continue;
            }
            // A source chosen meanwhile is the one to broadcast now
            if let Some(next) = inner.take_source_change() {
                source = next;
            }
            match broadcast_once(inner, &req, &mut config, &mut source) {
                BroadcastEnd::NotStarted(m) => {
                    tracing::warn!("Auracast: attempt {attempt}/{BROADCAST_ATTEMPTS} failed: {}", m.english());
                    if attempt == BROADCAST_ATTEMPTS {
                        break BroadcastEnd::Failed(Msg::with("error.auracast", &[&ADAPTER_NOT_BACK]));
                    }
                    attempt += 1;
                }
                other => break other,
            }
        };
    }
}

/// One broadcast on the running stack, or a new one when that stopped
/// working, until it ends. Another quality or latency asked for meanwhile
/// ([`Inner::take_broadcast_change`]) is taken in place and left in
/// `config` for a start after the adapter came back.
fn broadcast_once(
    inner: &Arc<Inner>,
    req: &StreamRequest,
    config: &mut BroadcastConfig,
    source: &mut SourceRequest,
) -> BroadcastEnd {
    let stopped = || inner.stop_requested();
    let host = match inner.ensure_host() {
        Ok(h) => h,
        Err(m) => return BroadcastEnd::NotStarted(m),
    };
    inner.note_broadcast_adapter();
    let until = Instant::now() + READY_WAIT;
    while !host.le_ready() && Instant::now() < until && !stopped() {
        inner.wait_tick(Duration::from_millis(100));
    }
    if stopped() {
        return BroadcastEnd::Stopped;
    }
    if !host.le_ready() {
        return BroadcastEnd::NotStarted(Msg::new("error.le_audio_unavailable"));
    }

    // 5.1 on two adapters: the front alone, once the rear is up on the
    // second adapter. While the gate holds the front until a hand-tuned
    // rear speaker is confirmed by hand, the status says so.
    if !crate::surround_rear::gate_pending().is_empty() {
        inner.notify(StreamState::Connecting, Msg::new("status.auracast_waiting_confirm"));
    }
    // The broadcast's volume, live from before the gate's wait: while the
    // front is held, the rear already plays on the second adapter, so the
    // master level must reach it (through its gain, read for the rear feed)
    // and the Windows volume must stay in sync — not only once the front
    // starts. The same session carries on for the front below.
    let mut mutes_output = req.mutes_output(source);
    let mut volume = crate::broadcast_volume::Session::new(source, mutes_output);
    let gain = Some(crate::broadcast_volume::gain());
    let own = {
        let mut tick = || {
            if let Some(level) = volume.tick(source, mutes_output) {
                inner.send_event(crate::service::ServiceEvent::Volume(level));
            }
        };
        match crate::surround_rear::own_part(config, &stopped, &mut tick) {
            Ok(c) => c,
            Err(why) if !stopped() => return BroadcastEnd::NotStarted(Msg::with("error.auracast", &[&why])),
            Err(_) => return BroadcastEnd::Stopped,
        }
    };
    if stopped() {
        return BroadcastEnd::Stopped;
    }
    let split = own.layout != config.layout;
    crate::matrix_mix::handle(crate::matrix_mix::Target::Auracast)
        .set_half(matches!(own.layout, broadcast::BroadcastLayout::Single(m) if m.is_half()));
    let mut started = match host.le_start_broadcast(own, &le_silence_set) {
        Ok(s) => s,
        Err(e) => {
            return if stopped() {
                BroadcastEnd::Stopped
            } else {
                BroadcastEnd::NotStarted(Msg::with("error.auracast", &[&e]))
            };
        }
    };
    // The matrix mixer feeds a matrix layout only; stereo, mono and split
    // keep the fixed downmix
    let mix = config.layout.is_matrix().then(|| crate::matrix_mix::handle(crate::matrix_mix::Target::Auracast));
    let mut audio = match LeAudioPath::start(
        source,
        &started,
        host.stats().clone(),
        LeAudioTo::Broadcast,
        mix.clone(),
        gain.clone(),
        None,
    ) {
        Ok(a) => a,
        Err(e) => {
            tracing::error!("Auracast: audio capture: {e}");
            host.le_stop_broadcast();
            return BroadcastEnd::Failed(Msg::new("error.wasapi_init"));
        }
    };

    inner.notify(StreamState::Streaming, Msg::new("status.broadcasting"));
    inner.set_le_stream(Some(LeStreamDetails::of(&started)));
    let layout = config.layout;
    // What the stream info and the mixer show of the capture
    let show = |audio: &LeAudioPath, source: &SourceRequest, started: &LeStreamStarted| {
        let plan = &started.status.plan;
        let channels = plan.channel_count() as u32;
        let rate = plan.top_sampling_hz();
        let rear = plan.cis.iter().flat_map(|c| &c.channels).any(|c| c.source.is_third_lane_on());
        let sub = crate::matrix_mix::sub_of(pipeline::mix::stream_outputs(
            &crate::matrix_mix::handle(crate::matrix_mix::Target::Auracast),
            plan.cis.iter().flat_map(|c| &c.channels).map(|c| c.source),
            rear,
        ));
        let format = audio.format();
        if layout.is_matrix() {
            crate::matrix_mix::set_live(
                crate::matrix_mix::Target::Auracast,
                Some(crate::matrix_mix::Live {
                    channels: usize::from(format.channels),
                    mask: audio.channel_mask(),
                    rear,
                    sub,
                }),
            );
        }
        inner.stream_info(StreamInfo {
            codec: CODEC_NAME.into(),
            bitrate_kbps: plan.sink_cis().map(|c| plan.preset_of(c).kbps_per_channel() * c.channels.len() as u32).sum(),
            sample_rate: rate,
            channels,
            bits: 0,
            source_sample_rate: format.sample_rate,
            source_channels: format.channels as u32,
            source_bits: (format.sample_format.bytes_per_sample() * 8) as u32,
            requested_codec: None,
            requested_in_use: false,
            abr: false,
            bitrate_capped: false,
            hi_res_set: false,
            low_latency: false,
            source: source.info(),
            details: None,
        });
    };
    show(&audio, source, &started);

    let mut output_mute = OutputMute::new();
    output_mute.tick(mutes_output);
    let mut discontinuities = DiscontinuityLog::default();
    let mut driver_health = crate::health::LeDriverHealth::start();
    // The transport lost the adapter (a reset or unplugged one), or the PC
    // slept: the stack reports no end of the broadcast, it just stops
    let adapter_gone = || host.stalled() || inner.power.stale();
    let mut lost = false;
    let mut adapter_lost = false;
    let mut capture_failed = false;
    // Why another configuration did not come up (the broadcast ends)
    let mut reconfig_failed: Option<String> = None;
    while !stopped() {
        inner.wait_tick(Duration::from_millis(200));
        // BIGs being set up again after slow sending take no other
        // configuration yet: it waits for them (a broadcast that does not
        // come back ends below)
        let change = inner.take_broadcast_change().and_then(|le| {
            if host.le_broadcast_streaming() {
                return Some(le);
            }
            inner.defer_broadcast_change(le);
            None
        });
        if let Some(le) = change {
            match broadcast_config(&le) {
                Ok(next) if next.layout == config.layout && next.code == config.code && next.name == config.name => {
                    tracing::info!(
                        "Auracast: configuration {} -> {}, latency {:?}",
                        config.preset.name,
                        next.preset.name,
                        le.broadcast.as_ref().map(|b| b.latency).unwrap_or_default()
                    );
                    audio.stop_now();
                    let own = crate::surround_rear::own_part_of_change(&next, split);
                    match host.le_reconfigure_broadcast(own, &le_silence_set) {
                        Ok(s) => {
                            started = s;
                            *config = next;
                            inner.set_le_stream(Some(LeStreamDetails::of(&started)));
                        }
                        // Nothing was changed: the capture goes on into
                        // the queue it had
                        Err(bt_api::LeReconfigureError::Refused(e)) => {
                            tracing::warn!("Auracast: the configuration stays {}: {e}", config.preset.name);
                        }
                        Err(bt_api::LeReconfigureError::Failed(e)) => {
                            // A stop asked for meanwhile ends the wait too
                            reconfig_failed = (!stopped()).then_some(e);
                            capture_failed = true;
                            break;
                        }
                    }
                    match LeAudioPath::start(
                        source,
                        &started,
                        host.stats().clone(),
                        LeAudioTo::Broadcast,
                        mix.clone(),
                        gain.clone(),
                        None,
                    ) {
                        Ok(a) => audio = a,
                        Err(e) => {
                            tracing::error!("Auracast: audio capture after the new configuration: {e}");
                            capture_failed = true;
                            break;
                        }
                    }
                    discontinuities = DiscontinuityLog::default();
                    show(&audio, source, &started);
                }
                Ok(_) => tracing::warn!("Auracast: another name, code or layout needs a new broadcast: not taken"),
                Err(e) => tracing::warn!("Auracast: the new configuration: {e}"),
            }
        }
        if let Some(next) = inner.take_source_change().filter(|n| n != source || *n == SourceRequest::TestTone) {
            // The BIGs stay: the old capture stops, the new one encodes into
            // the same queue (silence goes out in between)
            tracing::info!("Auracast: source {:?} -> {:?}", source, next);
            audio.stop_now();
            match LeAudioPath::start(
                &next,
                &started,
                host.stats().clone(),
                LeAudioTo::Broadcast,
                mix.clone(),
                gain.clone(),
                None,
            ) {
                Ok(a) => {
                    audio = a;
                    *source = next;
                    discontinuities = DiscontinuityLog::default();
                }
                Err(e) => {
                    tracing::error!("Auracast: audio capture of the new source: {e}");
                    match LeAudioPath::start(
                        source,
                        &started,
                        host.stats().clone(),
                        LeAudioTo::Broadcast,
                        mix.clone(),
                        gain.clone(),
                        None,
                    ) {
                        Ok(a) => {
                            audio = a;
                            // The request says the new source: back to this one
                            inner.keep_source(source.clone());
                        }
                        Err(e) => {
                            tracing::error!("Auracast: audio capture of the old source again: {e}");
                            capture_failed = true;
                            break;
                        }
                    }
                }
            }
            mutes_output = req.mutes_output(source);
            show(&audio, source, &started);
        }
        output_mute.tick(mutes_output);
        if let Some(level) = volume.tick(source, mutes_output) {
            inner.send_event(crate::service::ServiceEvent::Volume(level));
        }
        discontinuities.tick(audio.discontinuities());
        driver_health.tick();
        if adapter_gone() {
            adapter_lost = true;
            break;
        }
        if host.le_stream_lost() {
            lost = true;
            // A transport that failed may say so a moment after the BIG went
            let until = Instant::now() + Duration::from_secs(1);
            while !adapter_gone() && Instant::now() < until && !stopped() {
                inner.wait_tick(Duration::from_millis(100));
            }
            adapter_lost = adapter_gone();
            break;
        }
    }
    tracing::debug!(
        "broadcast: ended (stop requested {}, lost {lost}, adapter lost {adapter_lost}), {}",
        stopped(),
        le_stats_line(&host.le_stream_stats())
    );
    driver_health.finish();
    if !capture_failed {
        audio.stop();
    }
    crate::matrix_mix::set_live(crate::matrix_mix::Target::Auracast, None);
    drop(volume);
    // A stack without its adapter would only wait out the stop
    if !adapter_lost {
        host.le_stop_broadcast();
    }
    drop(output_mute);
    inner.set_le_stream(None);
    if let Some(why) = reconfig_failed {
        BroadcastEnd::Failed(Msg::with("error.auracast", &[&why]))
    } else if capture_failed && !stopped() {
        BroadcastEnd::Failed(Msg::new("error.wasapi_init"))
    } else if stopped() {
        BroadcastEnd::Stopped
    } else if adapter_lost {
        BroadcastEnd::AdapterLost
    } else if lost {
        BroadcastEnd::Failed(Msg::with("error.auracast", &[&"the adapter ended the broadcast"]))
    } else {
        BroadcastEnd::Stopped
    }
}

/// A device of the stream ended the link itself (turned off, or its user
/// switched it away), as `stream::device_turned_off`; the disconnection may
/// come a moment after the stream broke
fn device_turned_off(inner: &Inner, host: &dyn GattClient, devices: &[[u8; 6]]) -> bool {
    let until = Instant::now() + Duration::from_millis(1500);
    loop {
        // Off: one ended its link itself and none is connected any more (an
        // earbud in its case while the other is connected is not)
        let ours: Vec<_> = host.le_devices().into_iter().filter(|d| devices.contains(&d.addr.addr)).collect();
        let off = !ours.iter().any(|d| d.connected)
            && ours.iter().any(|d| !d.connected && matches!(d.last_error, 0x13 | 0x15));
        if off {
            return true;
        }
        if Instant::now() >= until || inner.stop_requested() {
            return false;
        }
        inner.wait_tick(Duration::from_millis(100));
    }
}

/// When the stream that plays on part of its set looks for the missing
/// members (a quiet scan, [`REJOIN_SCAN`] long): [`REJOIN_FIRST`] after
/// one went, then every [`REJOIN_EVERY`]; a member found that did not
/// make it into the stream doubles the wait, up to [`REJOIN_MAX`] (no gap
/// every few seconds for an earbud that advertises but does not stream),
/// and so does one that leaves again within [`REJOIN_SETTLE`] of joining
/// (in-ear detection that goes on and off)
struct Rejoin {
    next: Instant,
    wait: Duration,
    /// When the stream was last set up with every member
    restored_at: Option<Instant>,
}

impl Rejoin {
    fn new(now: Instant) -> Rejoin {
        Rejoin { next: now + REJOIN_FIRST, wait: REJOIN_EVERY, restored_at: None }
    }

    /// A member went
    fn look_soon(&mut self, now: Instant) {
        if self.restored_at.is_some_and(|t| now.saturating_duration_since(t) < REJOIN_SETTLE) {
            self.wait = (self.wait * 2).min(REJOIN_MAX);
            self.next = now + self.wait;
        } else {
            self.wait = REJOIN_EVERY;
            self.next = now + REJOIN_FIRST;
        }
    }

    fn due(&self, now: Instant) -> bool {
        now >= self.next
    }

    /// A look ended (found: the stream is set up again now)
    fn looked(&mut self, now: Instant, found: bool) {
        if !found {
            self.next = now + self.wait;
        }
    }

    /// The stream was set up with the member found: `complete`, every
    /// member in it
    fn restored(&mut self, now: Instant, complete: bool) {
        if complete {
            self.restored_at = Some(now);
        } else {
            self.wait = (self.wait * 2).min(REJOIN_MAX);
        }
        self.next = now + self.wait;
    }
}

/// What a stream is set up for
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SetUp {
    First,
    /// With a member back next to the one that played. Its stream just ran
    /// with the microphone, so a failure is no reason to try without it on a
    /// new link (that would drop the one that played too).
    Rejoin,
    /// After the stream was lost
    Reconnect,
}

/// The status of a stream that plays: which earbuds of a set do
/// ([`set_status_key`]), from the locations they report
fn set_status(host: &dyn Host, started: &LeStreamStarted, dropped: &[LeDeviceId], stalled: u32) -> Msg {
    let known = host.le_devices();
    let playing: Vec<u32> = started
        .status
        .devices
        .iter()
        .filter(|id| !dropped.contains(id))
        .map(|id| known.iter().find(|d| d.id == *id).map_or(0, |d| d.sink_locations))
        .collect();
    let partial = host.le_set_members_missing() > 0 || !dropped.is_empty();
    Msg::new(set_status_key(&playing, partial, stalled))
}

/// `playing`: the sink locations of the devices that play; `partial`, others
/// of the set do not; `stalled` CIS get no audio through. One earbud alone
/// is no fault: the status only names it, where its location tells the side.
fn set_status_key(playing: &[u32], partial: bool, stalled: u32) -> &'static str {
    const LR: u32 = LOCATION_FRONT_LEFT | LOCATION_FRONT_RIGHT;
    match playing.iter().map(|l| l & LR).collect::<Vec<_>>()[..] {
        // Which one gets no audio is not known here
        _ if stalled > 0 => "status.le_no_audio",
        [LOCATION_FRONT_LEFT] if partial => "status.le_set_left",
        [LOCATION_FRONT_RIGHT] if partial => "status.le_set_right",
        _ if partial => "status.le_set_partial",
        [LOCATION_FRONT_LEFT, LOCATION_FRONT_RIGHT] | [LOCATION_FRONT_RIGHT, LOCATION_FRONT_LEFT] => {
            "status.le_set_both"
        }
        _ => "status.connected",
    }
}

/// The missing members of the set, looked for (a quiet scan,
/// [`REJOIN_SCAN`] long; another when the one seen gives no answer, up to
/// [`LINK_TRIES`]) and the one that advertises again (out of its case)
/// connected, on a thread of its own while the session goes on with the
/// others
struct Joining {
    missing: Vec<[u8; 6]>,
    thread: std::thread::JoinHandle<Joined>,
}

enum Joined {
    NotSeen,
    Connected,
    Failed,
}

impl Joining {
    fn start(inner: &Arc<Inner>, host: &Arc<dyn Host>, missing: Vec<[u8; 6]>) -> Option<Joining> {
        if missing.is_empty() {
            return None;
        }
        let (inner, host, look_for) = (inner.clone(), host.clone(), missing.clone());
        std::thread::Builder::new()
            .name("le-join".into())
            .spawn(move || Joining::run(&inner, &*host, &look_for))
            .inspect_err(|e| tracing::warn!("LE Audio: no thread to look for the missing member: {e}"))
            .ok()
            .map(|thread| Joining { missing, thread })
    }

    fn run(inner: &Inner, host: &dyn LeCentral, missing: &[[u8; 6]]) -> Joined {
        for _ in 0..LINK_TRIES {
            if let Some(j) = Joining::try_one(inner, host, missing) {
                return j;
            }
            if inner.stop_requested() {
                break;
            }
        }
        Joined::NotSeen
    }

    /// One scan and connection; None: seen, but not at that address any more
    fn try_one(inner: &Inner, host: &dyn LeCentral, missing: &[[u8; 6]]) -> Option<Joined> {
        let Some((i, seen)) = host.le_find_any_quietly(missing, REJOIN_SCAN) else { return Some(Joined::NotSeen) };
        // A stop the scan's start may have taken for an earlier one
        if inner.stop_requested() {
            return Some(Joined::NotSeen);
        }
        let member = bt_api::addr_str(&missing[i]);
        tracing::info!("LE Audio: {member} of the set is back (as {}), connecting it", seen.addr);
        let t = Instant::now();
        match host.le_connect_within(seen.addr, &seen.name, LINK_TIMEOUT, CONNECT_TIMEOUT) {
            Ok(_) => {
                tracing::info!(
                    "LE Audio: {member} connected in {} ms, setting the stream up with it",
                    t.elapsed().as_millis()
                );
                Some(Joined::Connected)
            }
            Err(e) => {
                tracing::warn!("LE Audio: connecting {member} failed ({e})");
                (e != bt_api::LE_NO_LINK).then_some(Joined::Failed)
            }
        }
    }
}

/// After the stream with a member back failed: the devices to set it up
/// with, those that `played` and are `linked` still, else the others linked
/// (the one that played went while the member came back)
fn fall_back_to(played: &[LeDeviceId], linked: &[LeDeviceId]) -> Vec<LeDeviceId> {
    let keep: Vec<LeDeviceId> = played.iter().copied().filter(|id| linked.contains(id)).collect();
    if keep.is_empty() { linked.to_vec() } else { keep }
}

/// How long a set-up looks for the members not connected, for
/// `bt_api::LeUnicast::le_set_member_wait`: shortly where one that comes later joins
/// the playing stream (reconnecting is on and the members' addresses,
/// `known` of them, are known to look for); else CSIP's own time
fn member_wait(auto_reconnect: bool, known: usize, how: SetUp) -> Option<Duration> {
    let wait = if how == SetUp::Reconnect { MEMBER_WAIT_RECONNECT } else { MEMBER_WAIT };
    (auto_reconnect && known > 1).then_some(wait)
}

/// `a` is in `left` and went only now
fn just_left(left: &[([u8; 6], Instant)], a: &[u8; 6]) -> bool {
    left.iter().any(|(l, at)| l == a && at.elapsed() < JUST_LEFT)
}

/// The members of the set missing from the stream
fn missing_members(
    inner: &Inner,
    host: &dyn Host,
    device: [u8; 6],
    devices: &[[u8; 6]],
    started: &LeStreamStarted,
    dropped: &[LeDeviceId],
) -> Vec<[u8; 6]> {
    let mut members = devices.to_vec();
    members.extend(other_set_members(inner, host, device, devices));
    let playing: Vec<[u8; 6]> = host
        .le_devices()
        .into_iter()
        .filter(|d| d.connected && started.status.devices.contains(&d.id) && !dropped.contains(&d.id))
        .map(|d| d.addr.addr)
        .collect();
    members.into_iter().filter(|a| !playing.contains(a)).collect()
}

/// Every try was cut while the stored key secured the link: the device
/// forgot the pairing (JBL Tour Pro 3, Airoha: it lets the encryption time
/// out instead of saying it has no key; it said "PIN or Key Missing" over
/// classic the same minute). A cut now and then is a busy device.
fn forgot_pairing(securing_cuts: u32) -> bool {
    securing_cuts >= LINK_TRIES
}

/// The other members of `device`'s coordinated set (the other earbud), not
/// in `devices` already: either one may be the earbud out of its case
fn other_set_members(inner: &Inner, host: &dyn Host, device: [u8; 6], devices: &[[u8; 6]]) -> Vec<[u8; 6]> {
    let sets = inner.known_le_sets(Some(host));
    let Some(group) = sets.group_of(&bt_api::addr_str(&device)) else { return Vec::new() };
    group.iter().filter_map(|a| bt_api::parse_addr(a)).filter(|a| !devices.contains(a)).collect()
}

enum LeWait {
    Back([u8; 6]),
    RestartStack,
    Ended,
}

/// The headphones were turned off: waits until one of `devices` (the
/// earbuds of a set) advertises again: its address. `RestartStack` when
/// sleep or a stalled/unresponsive controller requires a fresh stack so
/// waiting can continue; `Ended` when stopped or automatic reconnecting is off
/// (for `device`, the session's, too).
fn wait_for_device(inner: &Inner, host: &dyn Host, device: [u8; 6], devices: &[[u8; 6]]) -> LeWait {
    inner.waiting_for_device();
    let t = Instant::now();
    let mut last_probe = Instant::now();
    let outcome = loop {
        if inner.stop_requested() || !inner.reconnects(device) {
            break LeWait::Ended;
        }
        if inner.power.suspending() || inner.power.stale() || host.stalled() {
            break LeWait::RestartStack;
        }
        if last_probe.elapsed() >= Duration::from_secs(30) {
            last_probe = Instant::now();
            if !host.controller_responds(crate::service::CONTROLLER_PROBE) {
                break LeWait::RestartStack;
            }
        }
        if let Some((i, _)) = host.le_find_any(devices, OFF_FIND) {
            break LeWait::Back(devices[i]);
        }
        inner.wait_tick(Duration::from_millis(200));
    };
    let back = match outcome {
        LeWait::Back(a) => Some(a),
        LeWait::RestartStack | LeWait::Ended => None,
    };
    tracing::debug!("le device off: waited {} s, back {:?}", t.elapsed().as_secs(), back.map(|a| bt_api::addr_str(&a)));
    inner.done_waiting_for_device(back.is_some());
    outcome
}

/// Finds (address type, name, current RPA) and connects each device in
/// order; the first one's name is the profile's when it has one. In place
/// of the first device, one of `others` (the rest of its coordinated set)
/// that shows up first is connected: the earbud out of its case (none of
/// `skip`, on their way off). CSIP then connects the rest of the set.
fn connect_devices(
    host: &dyn Host,
    devices: &[[u8; 6]],
    others: &[[u8; 6]],
    skip: &[[u8; 6]],
    first_name: &str,
    stopped: &dyn Fn() -> bool,
) -> Result<Vec<LeDeviceId>, Msg> {
    let mut ids = Vec::with_capacity(devices.len());
    for (i, &asked) in devices.iter().enumerate() {
        let mut addr = asked;
        let mut target = LeAddr { addr, addr_type: LeAddr::PUBLIC };
        let mut name = if i == 0 { first_name.to_string() } else { String::new() };
        let t = Instant::now();
        let mut look_for = vec![asked];
        if i == 0 {
            look_for.extend_from_slice(others);
            if look_for.iter().any(|a| !skip.contains(a)) {
                look_for.retain(|a| !skip.contains(a));
            }
        }
        // Addresses that were seen and gave no answer: another one first
        let mut silent: Vec<[u8; 6]> = Vec::new();
        let mut advert = String::new();
        let mut classic_released = false;
        // Tries cut while the stored key secured the link
        let mut securing_cuts: u32 = 0;
        for attempt in 1..=LINK_TRIES {
            let mut seen = false;
            // One connected already (the earbud that played on, one connected
            // while it did) advertises no more: no scan for it
            let linked = host.le_devices();
            let linked = linked
                .iter()
                .filter(|d| d.connected)
                .find(|d| d.addr.addr == asked && look_for.contains(&asked))
                .or_else(|| linked.iter().filter(|d| d.connected).find(|d| look_for.contains(&d.addr.addr)));
            if let Some(d) = linked {
                addr = d.addr.addr;
                target = d.addr;
                tracing::debug!("le connect: {} connected already as {:?}", bt_api::addr_str(&addr), d.id);
            } else if let Some((which, found)) = host.le_find_any_avoiding(&look_for, &silent, FIND_TIMEOUT) {
                seen = true;
                addr = look_for[which];
                if addr != asked {
                    tracing::info!(
                        "LE Audio: {} is not around, connecting {} of its coordinated set",
                        bt_api::addr_str(&asked),
                        bt_api::addr_str(&addr)
                    );
                }
                tracing::debug!(
                    "le connect: {} found in {} ms as {} \"{}\" rssi {}",
                    bt_api::addr_str(&addr),
                    t.elapsed().as_millis(),
                    found.addr,
                    found.name,
                    found.rssi
                );
                // The address it advertises now (an RPA of a bonded device)
                target = found.addr;
                advert = found.advert_kind();
                if name.is_empty() {
                    name = found.name;
                }
            } else if attempt > 1 {
                return Err(Msg::with("error.le_audio_connect", &[&bt_api::LE_NO_LINK]));
            } else {
                tracing::debug!(
                    "le connect: {} not found in {} ms, trying its public address",
                    bt_api::addr_str(&addr),
                    t.elapsed().as_millis()
                );
            }
            if stopped() {
                return Err(Msg::new("status.ready"));
            }
            let t = Instant::now();
            // Seen just now, or of a set (the one asked for may be off): soon
            let link = if seen || (i == 0 && !others.is_empty()) { LINK_TIMEOUT } else { CONNECT_TIMEOUT };
            match host.le_connect_within(target, &name, link, CONNECT_TIMEOUT) {
                Ok(id) => {
                    tracing::debug!("le connect: {target} connected as {id:?} in {} ms", t.elapsed().as_millis());
                    ids.push(id);
                    break;
                }
                Err(e) => {
                    tracing::debug!("le connect: {target} failed after {} ms: {e}", t.elapsed().as_millis());
                    // The classic link of a stream that ended (kept, issue
                    // #270) keeps some earbuds from answering over LE:
                    // closed, and the same earbud tried again
                    if e == bt_api::LE_NO_LINK
                        && !classic_released
                        && attempt < LINK_TRIES
                        && !stopped()
                        && host.release_classic_link(addr)
                    {
                        classic_released = true;
                        continue;
                    }
                    if e == bt_api::LE_NO_LINK && seen {
                        tracing::info!("LE Audio: {target} was seen and gave no answer, its advert: {advert}");
                        silent.push(target.addr);
                    }
                    // At another address by now: looked for again
                    if e == bt_api::LE_NO_LINK && seen && attempt < LINK_TRIES && !stopped() {
                        continue;
                    }
                    // Cut while the stored key secured it (the device busy
                    // closing its classic link, a lost link): the key is
                    // fine, once more
                    if e.starts_with(bt_api::LE_SECURING_CUT) {
                        securing_cuts += 1;
                        if attempt < LINK_TRIES && !stopped() {
                            continue;
                        }
                    }
                    // The device does not take the saved keys (paired with
                    // another adapter, or reset): pairing again is the way
                    let key = if e.starts_with("encryption failed") || forgot_pairing(securing_cuts) {
                        "error.le_audio_pairing_lost"
                    } else if e.starts_with(bt_api::LE_PAIRING_REFUSED) {
                        // It keeps an old pairing: pairing mode, not "Pair again"
                        "error.le_audio_pairing_refused"
                    } else {
                        "error.le_audio_connect"
                    };
                    return Err(Msg::with(key, &[&e]));
                }
            }
        }
    }
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_every_try_cut_while_securing_means_a_forgotten_pairing() {
        assert!(!forgot_pairing(LINK_TRIES - 1));
        assert!(forgot_pairing(LINK_TRIES));
    }

    #[test]
    fn a_failed_duplex_is_refused_once_each() {
        let (vendor, lc3) = (std::cell::Cell::new(false), std::cell::Cell::new(false));
        // Neither failed: another cause
        assert!(!refuse_duplex(false, false, &vendor, &lc3));
        // The vendor duplex steps aside alone, the LC3 one is still tried
        assert!(refuse_duplex(true, false, &vendor, &lc3));
        assert_eq!((vendor.get(), lc3.get()), (true, false));
        // The LC3 one failed too (or alone: a module added it, issue #743)
        assert!(refuse_duplex(false, true, &vendor, &lc3));
        assert_eq!((vendor.get(), lc3.get()), (true, true));
        // Refused both: no more tries of the same
        assert!(!refuse_duplex(true, false, &vendor, &lc3) && !refuse_duplex(false, true, &vendor, &lc3));
    }

    #[test]
    fn no_answer_failure_is_only_a_connect_no_link() {
        // The failures that trigger the classic kick: a device that does not
        // answer at its address (and the link going down during setup).
        assert!(no_answer_failure(&Msg::with("error.le_audio_connect", &[&bt_api::LE_NO_LINK])));
        assert!(no_answer_failure(&Msg::with("error.le_audio_connect", &[&bt_api::LE_LINK_DOWN])));
        // Other connect failures, and other message keys, are not.
        assert!(!no_answer_failure(&Msg::with("error.le_audio_connect", &[&bt_api::LE_PAIRING_REFUSED])));
        assert!(!no_answer_failure(&Msg::with("error.le_audio_pairing_lost", &[&bt_api::LE_NO_LINK])));
        assert!(!no_answer_failure(&Msg::with("error.le_audio_stream", &[&bt_api::LE_NO_LINK])));
        assert!(!no_answer_failure(&Msg::new("status.reconnect_attempt")));
    }

    /// Three reports in a row with 50 late SDUs out of 200 sent across two
    /// sinks (25 % loss); 300 sets and 150 late SDUs from there
    fn after_heavy_loss() -> LossRecovery {
        let mut recovery = LossRecovery::default();
        for n in 1..=3 {
            assert!(!recovery.observe(100 * n, 50 * n, 2));
        }
        recovery
    }

    #[test]
    fn heavy_loss_recovers_after_two_fresh_clean_reports_once() {
        let mut recovery = after_heavy_loss();

        // A duplicate snapshot is not another clean report.
        assert!(!recovery.observe(300, 150, 2));
        assert!(!recovery.observe(400, 150, 2));
        assert!(!recovery.observe(400, 150, 2));
        assert!(recovery.observe(500, 150, 2));
        assert!(!recovery.observe(600, 150, 2));
    }

    #[test]
    fn a_short_burst_of_loss_does_not_set_the_stream_up_again() {
        let mut recovery = LossRecovery::default();

        // Two heavy reports, a clean one between them and the next two
        for (sets, late) in [(100, 50), (200, 100), (300, 100), (400, 150), (500, 200)] {
            assert!(!recovery.observe(sets, late, 2));
        }
        for sets in [600, 700, 800, 900] {
            assert!(!recovery.observe(sets, 200, 2));
        }
    }

    #[test]
    fn a_new_late_sdu_restarts_the_clean_report_streak() {
        let mut recovery = after_heavy_loss();

        assert!(!recovery.observe(400, 150, 2));
        // One new late SDU interrupts the first clean report.
        assert!(!recovery.observe(500, 151, 2));
        assert!(!recovery.observe(600, 151, 2));
        assert!(recovery.observe(700, 151, 2));
    }

    #[test]
    fn one_sink_does_not_arm_loss_recovery() {
        let mut recovery = LossRecovery::default();

        for n in 1..=3 {
            assert!(!recovery.observe(100 * n, 50 * n, 1));
        }
        assert!(!recovery.observe(400, 150, 1));
        assert!(!recovery.observe(500, 150, 2));
        assert!(!recovery.observe(600, 150, 2));
    }

    #[test]
    fn counter_resets_clear_loss_recovery() {
        for (sets, late) in [(10, 160), (500, 0)] {
            let mut recovery = after_heavy_loss();

            assert!(!recovery.observe(400, 150, 2));
            // Exercise a sets-counter reset and a late-counter reset.
            assert!(!recovery.observe(sets, late, 2));
            assert!(!recovery.observe(sets + 100, late, 2));
            assert!(!recovery.observe(sets + 200, late, 2));
        }
    }

    #[test]
    fn a_resync_that_does_not_help_doubles_the_wait() {
        let mut restarts = RestartBackoff::default();
        let start = Instant::now();
        let mut at = Vec::new();
        // Asked for again 5 s after each restart, looked at every second
        for s in 0..4 * 3600 {
            let now = start + Duration::from_secs(s);
            let resync = at.last().is_none_or(|&last| s >= last + 5);
            if restarts.wait(now, false, resync).is_zero() && resync {
                restarts.restarted(now, true);
                at.push(s);
            }
        }
        let gaps: Vec<u64> = at.windows(2).map(|w| (w[1] - w[0]) / 60).collect();
        assert_eq!(gaps, [1, 2, 4, 8, 16, 32, 32, 32, 32, 32, 32]);
    }

    #[test]
    fn a_resync_that_helped_ends_the_backoff() {
        let start = Instant::now();
        let after = |s| start + Duration::from_secs(s);
        let mut restarts = RestartBackoff::default();
        for s in [0, 60, 180] {
            assert!(restarts.wait(after(s), false, true).is_zero());
            restarts.restarted(after(s), true);
        }
        assert_eq!(restarts.wait(after(200), false, true), Duration::from_secs(220));
        // A short pause in the requests (a window with loss) is no recovery
        assert_eq!(restarts.wait(after(300), false, false), Duration::from_secs(120));
        // In line for five minutes: the plain cooldown again
        assert!(restarts.wait(after(500), false, false).is_zero());
        restarts.restarted(after(500), true);
        assert_eq!(restarts.wait(after(510), false, true), Duration::from_secs(50));
    }

    #[test]
    fn heavy_loss_keeps_the_plain_cooldown() {
        let start = Instant::now();
        let after = |s| start + Duration::from_secs(s);
        let mut restarts = RestartBackoff::default();
        for s in [0, 60, 180] {
            restarts.wait(after(s), false, true);
            restarts.restarted(after(s), true);
        }
        assert_eq!(restarts.wait(after(210), true, false), Duration::from_secs(30));
        assert!(restarts.wait(after(240), true, false).is_zero());
        assert!(!restarts.wait(after(240), false, true).is_zero());
    }

    #[test]
    fn a_broadcast_latency_reaches_both_presets_of_the_big() {
        let le = |latency| LeRequest {
            preset: Some("48_2_2".into()),
            broadcast: Some(crate::le_request::LeBroadcast {
                name: "Speakers".into(),
                rear_preset: Some("48_4_2".into()),
                latency,
                ..Default::default()
            }),
            ..LeRequest::default()
        };
        let values = |p: &le_audio::presets::StreamPreset| (p.presentation_delay_us, p.max_transport_latency_ms, p.rtn);
        let normal = broadcast_config(&le(le_audio::broadcast::BroadcastLatency::Normal)).unwrap();
        assert_eq!(values(&normal.preset), (40_000, 65, 4));
        let low = broadcast_config(&le(le_audio::broadcast::BroadcastLatency::Low)).unwrap();
        assert_eq!(
            (values(&low.preset), values(low.rear_preset.as_ref().unwrap())),
            ((20_000, 20, 2), (20_000, 20, 2))
        );
        // A rear at another sample rate: the front's for one audio stream,
        // its own for 5.1 on two adapters
        let mut other = le(le_audio::broadcast::BroadcastLatency::Normal);
        other.broadcast.as_mut().unwrap().rear_preset = Some("24_2_2".into());
        assert_eq!(broadcast_config(&other).unwrap().rear_preset, None);
        other.broadcast.as_mut().unwrap().layout =
            broadcast::BroadcastLayout::Single(broadcast::SingleMode::SurroundPair);
        assert_eq!(broadcast_config(&other).unwrap().rear_preset.map(|r| r.sampling_hz), Some(24000));
        let lowest = broadcast_config(&le(le_audio::broadcast::BroadcastLatency::Lowest)).unwrap();
        assert_eq!(values(&lowest.preset), (10_000, 10, 1));
        assert_eq!(lowest.preset.octets, 100);
    }

    #[test]
    fn a_member_that_leaves_again_soon_is_waited_for_longer() {
        let t = Instant::now();
        let mut r = Rejoin::new(t);
        assert!(!r.due(t) && r.due(t + REJOIN_FIRST));
        // Gone, back with every member
        r.look_soon(t);
        r.restored(t + Duration::from_secs(4), true);
        // Gone again within REJOIN_SETTLE: twice the wait each time
        let mut at = t + Duration::from_secs(10);
        for wait in [8, 16, 32, 60, 60] {
            r.look_soon(at);
            assert!(!r.due(at + Duration::from_secs(wait) - Duration::from_millis(1)), "{wait} s");
            assert!(r.due(at + Duration::from_secs(wait)));
            at += Duration::from_secs(wait);
            r.restored(at, true);
            at += Duration::from_secs(5);
        }
        // Gone after it stayed longer: soon again
        at += REJOIN_SETTLE;
        r.look_soon(at);
        assert!(r.due(at + REJOIN_FIRST));
        r.looked(at + REJOIN_FIRST, false);
        assert!(r.due(at + REJOIN_FIRST + REJOIN_EVERY));
    }

    #[test]
    fn a_member_found_that_does_not_stream_doubles_the_wait() {
        let t = Instant::now();
        let mut r = Rejoin::new(t);
        r.restored(t, false);
        assert!(!r.due(t + REJOIN_EVERY) && r.due(t + 2 * REJOIN_EVERY));
        r.restored(t, false);
        assert!(r.due(t + 4 * REJOIN_EVERY));
    }

    #[test]
    fn exact_pins_the_test_stream_to_the_forced_presets() {
        // Without exact, the forced sink preset leads but the usual fallback
        // order follows (so a codec that will not hold descends to another).
        let base = LeRequest {
            preferred_preset: Some("48_5_gr".into()),
            preferred_mic_preset: Some("32_1_gs".into()),
            headset_mic: bt_api::HeadsetMic::On,
            ..LeRequest::default()
        };
        let (loose, _) = stream_request(&base);
        assert_eq!(loose.preset_order.first().map(String::as_str), Some("48_5_gr"));
        assert!(loose.preset_order.len() > 1, "fallback order kept: {:?}", loose.preset_order);

        // With exact (the codec tester), only the forced sink and mic presets
        // remain — no descent to another codec.
        let (exact, _) = stream_request(&LeRequest { exact: true, ..base });
        assert_eq!(exact.preset_order, vec!["48_5_gr".to_string()]);
        assert_eq!(exact.source_preset_order, vec!["32_1_gs".to_string()]);
        assert!(exact.source_preset_exact);
    }

    #[test]
    fn a_developer_microphone_preset_is_taken_as_it_is() {
        let le = LeRequest { headset_mic: bt_api::HeadsetMic::On, ..LeRequest::default() };
        let (mut r, _) = stream_request(&le);
        apply_debug(&mut r, &LeDebug::default());
        assert!(!r.source_preset_exact);
        apply_debug(&mut r, &LeDebug { mic_preset: "32_2_1".into(), ..LeDebug::default() });
        assert_eq!((r.source_preset_order.as_slice(), r.source_preset_exact), (&["32_2_1".to_string()][..], true));
    }

    #[test]
    fn a_developer_media_preset_is_taken_as_it_is() {
        let (mut r, _) = stream_request(&LeRequest::default());
        assert!(r.sinks_follow_microphone);
        apply_debug(&mut r, &LeDebug { media_preset: "32_2_2".into(), ..LeDebug::default() });
        assert_eq!(r.preset_order, ["32_2_2"]);
        assert!(!r.sinks_follow_microphone);
    }

    #[test]
    fn the_developer_game_context_needs_both_presets() {
        let game = |media: &str, mic: &str, on: bool| {
            let (mut r, _) = stream_request(&LeRequest::default());
            let d =
                LeDebug { media_preset: media.into(), mic_preset: mic.into(), game_context: on, ..LeDebug::default() };
            apply_debug(&mut r, &d);
            r.duplex_sinks
        };
        let d = game("48_5_1", "16_1_1", true).unwrap();
        assert_eq!(d.presets, ["48_5_1"]);
        assert_eq!(d.contexts, le_audio::defs::CONTEXT_GAME);
        assert_eq!((d.source_rate, d.source_preset.as_deref()), (16_000, Some("16_1_1")));
        assert_eq!(game("48_5_1", "16_1_1", false), None);
        assert_eq!(game("48_5_1", "", true), None);
        assert_eq!(game("", "16_1_1", true), None);
    }

    #[test]
    fn a_device_read_without_ascs_is_not_le_audio() {
        let addr = [0x58, 0x18, 0x62, 0x02, 0x7A, 0xD7];
        let d = |ready, has_ascs| bt_api::LeDeviceInfo {
            id: bt_api::LeDeviceId(1),
            addr: bt_api::LeAddr { addr, addr_type: 0 },
            name: "Headphones".into(),
            connected: true,
            ready,
            last_error: 0,
            sink_locations: 0,
            sink_ases: 0,
            has_ascs,
            pacs: String::new(),
            source_locations: 0,
            source_ases: 0,
            source_pacs: String::new(),
            roles: String::new(),
        };
        assert!(no_le_audio(&[d(true, false)], addr));
        // Not read yet, or an LE Audio device: kept
        assert!(!no_le_audio(&[d(false, false)], addr));
        assert!(!no_le_audio(&[d(true, true)], addr));
        // Another device
        assert!(!no_le_audio(&[d(true, false)], [0; 6]));
        assert!(!no_le_audio(&[], addr));
        // Read without ASCS: dropped unless it streamed before (PAC
        // records kept), as a WF-1000XM6 met on its nameless address
        let address = "58:18:62:02:7A:D7";
        let mut streamed = std::collections::BTreeMap::new();
        assert!(drop_le_side(&[d(true, false)], addr, address, &streamed));
        streamed.insert(address.into(), crate::devices::LePresets { sinks: vec![], mics: vec![] });
        assert!(drop_le_side(&[d(true, false)], addr, address, &streamed));
        streamed.insert(address.into(), crate::devices::LePresets { sinks: vec!["48_4_2".into()], mics: vec![] });
        assert!(!drop_le_side(&[d(true, false)], addr, &address.to_lowercase(), &streamed));
        assert!(!drop_le_side(&[d(true, true)], addr, address, &std::collections::BTreeMap::new()));
    }

    #[test]
    fn refused_while_off_or_for_app_capture() {
        let app = SourceRequest::Application { exe: "x.exe".into() };
        assert_eq!(refusal(false, &SourceRequest::SystemLoopback), Some("error.le_audio_disabled"));
        assert_eq!(refusal(false, &app), Some("error.le_audio_disabled"));
        assert_eq!(refusal(true, &app), Some("error.le_audio_capture"));
        assert_eq!(refusal(true, &SourceRequest::SystemLoopback), None);
        assert_eq!(refusal(true, &SourceRequest::TestTone), None);
        let virt = SourceRequest::VirtualDevice { id: "{x}".into(), name: "CABLE".into(), auto_switch: true };
        assert_eq!(refusal(true, &virt), None);
        // The messages exist in English
        for key in [
            "error.le_audio_disabled",
            "error.le_audio_capture",
            "error.le_audio_unavailable",
            "error.le_audio_pairing_lost",
        ] {
            assert_ne!(Msg::new(key).english(), key);
        }
        assert!(Msg::with("error.le_audio_connect", &[&"timeout"]).english().contains("(timeout)"));
        assert!(Msg::with("error.le_audio_stream", &[&"no ISO buffers"]).english().contains("(no ISO buffers)"));
    }

    #[test]
    fn the_status_names_the_earbuds_that_play() {
        let (l, r) = (LOCATION_FRONT_LEFT, LOCATION_FRONT_RIGHT);
        assert_eq!(set_status_key(&[l, r], false, 0), "status.le_set_both");
        assert_eq!(set_status_key(&[r, l], false, 0), "status.le_set_both");
        assert_eq!(set_status_key(&[l], true, 0), "status.le_set_left");
        assert_eq!(set_status_key(&[r], true, 0), "status.le_set_right");
        // No side reported, or both on one device
        assert_eq!(set_status_key(&[0], true, 0), "status.le_set_partial");
        assert_eq!(set_status_key(&[l | r], true, 0), "status.le_set_partial");
        // A CIS without audio: not known whose
        assert_eq!(set_status_key(&[l, r], false, 1), "status.le_no_audio");
        // No set: headphones, two of them, one earbud without a set
        assert_eq!(set_status_key(&[l | r], false, 0), "status.connected");
        assert_eq!(set_status_key(&[l | r, l | r], false, 0), "status.connected");
        assert_eq!(set_status_key(&[l], false, 0), "status.connected");
    }

    #[test]
    fn a_failed_rejoin_falls_back_to_whichever_earbud_is_there() {
        let (l, r) = (LeDeviceId(0), LeDeviceId(1));
        // The one that played first, without the member that failed
        assert_eq!(fall_back_to(&[l], &[l, r]), [l]);
        assert_eq!(fall_back_to(&[l], &[l]), [l]);
        // Swapped: the one that played went into its case meanwhile
        assert_eq!(fall_back_to(&[l], &[r]), [r]);
        assert_eq!(fall_back_to(&[l], &[]), []);
    }

    #[test]
    fn the_wait_for_members_is_short_only_when_a_late_one_can_join() {
        assert_eq!(member_wait(true, 2, SetUp::First), Some(MEMBER_WAIT));
        assert_eq!(member_wait(true, 2, SetUp::Rejoin), Some(MEMBER_WAIT));
        // The sound is back first, the other one joins
        assert_eq!(member_wait(true, 2, SetUp::Reconnect), Some(MEMBER_WAIT_RECONNECT));
        // Reconnecting off: nothing looks for it later
        assert_eq!(member_wait(false, 2, SetUp::First), None);
        assert_eq!(member_wait(false, 2, SetUp::Reconnect), None);
        // The first stream to a set: the other address is not known yet
        assert_eq!(member_wait(true, 1, SetUp::First), None);
    }

    #[test]
    fn an_earbud_that_left_a_while_ago_is_not_on_its_way_off() {
        let now = Instant::now();
        let Some(before) = now.checked_sub(JUST_LEFT) else { return };
        let left = [([1; 6], now), ([2; 6], before)];
        assert!(just_left(&left, &[1; 6]));
        assert!(!just_left(&left, &[2; 6]));
        assert!(!just_left(&left, &[3; 6]));
    }

    #[test]
    fn lc3_delay_is_a_frame_and_its_look_ahead() {
        assert_eq!(lc3_delay_us(7500), 11500);
        assert_eq!(lc3_delay_us(10000), 12500);
    }

    #[test]
    fn stats_line_as_v1() {
        let s = bt_api::LeStreamStats {
            sets_encoded: 490,
            sets_sent: 500,
            sdus_sent: 1000,
            bytes_sent: 155000,
            silence_sets: 10,
            underruns: 1,
            overflows: 2,
            send_errors: 0,
            prefill: 5,
            ..Default::default()
        };
        assert_eq!(
            le_stats_line(&s),
            "LE Audio: 500 SDU sets sent (1000 SDUs), 490 encoded, 10 silence, 1 underruns, 2 dropped, 0 send errors"
        );
    }

    #[test]
    fn profile_game_duplex_needs_the_switch_and_both_presets() {
        let le = LeRequest {
            preferred_call_preset: Some("48_5_1".into()),
            preferred_mic_preset: Some("32_1_1".into()),
            call_game: true,
            ..LeRequest::default()
        };
        let duplex = profile_game_duplex(&le).unwrap();
        assert_eq!(duplex.presets, ["48_5_1"]);
        assert_eq!(duplex.contexts, le_audio::defs::CONTEXT_GAME);
        assert_eq!((duplex.source_rate, duplex.source_preset.as_deref()), (32000, Some("32_1_1")));
        assert_eq!(profile_game_duplex(&LeRequest { call_game: false, ..le.clone() }), None);
        assert_eq!(profile_game_duplex(&LeRequest { preferred_call_preset: None, ..le.clone() }), None);
        assert_eq!(profile_game_duplex(&LeRequest { preferred_mic_preset: None, ..le }), None);
    }

    #[test]
    fn the_automatic_call_request_leaves_the_profiles_presets_out() {
        let le = LeRequest {
            preferred_preset: Some("48_4_2".into()),
            preferred_call_preset: Some("48_5_1".into()),
            preferred_mic_preset: Some("32_1_1".into()),
            call_game: true,
            headset_mic: bt_api::HeadsetMic::On,
            ..LeRequest::default()
        };
        let auto = automatic_call_request(&le, &LeDebug::default()).unwrap();
        let usual = LeStreamRequest { conversational: true, ..LeStreamRequest::default() };
        assert_eq!(auto, usual);
        // The LC3 cards' presets every device takes still apply
        let d = LeDebug { mic_preset: "16_2_1".into(), ..LeDebug::default() };
        assert_eq!(automatic_call_request(&le, &d).unwrap().source_preset_order, ["16_2_1"]);
        // A profile without presets for the microphone: nothing else to try
        let plain = LeRequest { preferred_call_preset: None, preferred_mic_preset: None, ..le };
        assert_eq!(automatic_call_request(&plain, &LeDebug::default()), None);
    }

    #[test]
    fn a_silent_microphone_next_to_game_needs_sdus_and_no_frame() {
        let c = |sdus, decoded| pipeline::le_rx::MicCounters { sdus, decoded, ..Default::default() };
        assert!(game_mic_silent(&c(GAME_MIC_CHECK_SDUS, 0)));
        // Too early, nothing received at all, or a frame decoded
        assert!(!game_mic_silent(&c(GAME_MIC_CHECK_SDUS - 1, 0)));
        assert!(!game_mic_silent(&c(0, 0)));
        assert!(!game_mic_silent(&c(5000, 1)));
    }

    #[test]
    fn preset_and_low_latency() {
        let (r, ll) = stream_request(&LeRequest::default());
        assert_eq!((r, ll), (LeStreamRequest::default(), false));
        // The profile's choice or the flag
        assert!(stream_request(&LeRequest { low_latency: true, ..LeRequest::default() }).1);
        // An explicit preset wins
        let le = LeRequest { preset: Some("48_2_2".into()), low_latency: true, ..LeRequest::default() };
        let (r, ll) = stream_request(&le);
        assert_eq!(r.preset_order, ["48_2_2"]);
        assert!(!ll);
        assert!(!r.conversational);
        // With the microphone too: the sinks keep the explicit preset
        let le =
            LeRequest { preset: Some("48_2_2".into()), headset_mic: bt_api::HeadsetMic::On, ..LeRequest::default() };
        let (r, _) = stream_request(&le);
        assert!(r.conversational);
        assert!(!r.sinks_follow_microphone);
        // The headset microphone: the conversational configuration
        let (r, _) = stream_request(&LeRequest { headset_mic: bt_api::HeadsetMic::On, ..LeRequest::default() });
        assert!(r.conversational);
        // Auto: the media configuration first, the microphone added while an
        // app records (issue #86)
        let (r, _) = stream_request(&LeRequest { headset_mic: bt_api::HeadsetMic::Auto, ..LeRequest::default() });
        assert!(!r.conversational);
        assert!(r.sinks_follow_microphone);
        assert_eq!(r.source_rate, None);
        // The microphone's rate chosen
        let le = LeRequest { headset_mic: bt_api::HeadsetMic::On, mic_rate: Some(16000), ..LeRequest::default() };
        assert_eq!(stream_request(&le).0.source_rate, Some(16000));
    }

    #[test]
    fn a_preset_chosen_by_hand_comes_first_then_the_usual_ones() {
        let le = LeRequest {
            preferred_preset: Some("48_4_2".into()),
            preferred_mic_preset: Some("16_2_1".into()),
            low_latency: true,
            ..LeRequest::default()
        };
        let (r, ll) = stream_request(&le);
        assert!(!ll, "the preset chosen wins over LC3 LL");
        assert_eq!(r.preset_order, ["48_4_2", "48_6_2", "48_2_2", "32_2_2", "24_2_2", "16_2_2"]);
        assert!(!r.sinks_follow_microphone);
        assert_eq!(r.source_preset_order[0], "16_2_1");
        assert_eq!(r.source_preset_order.iter().filter(|p| *p == "16_2_1").count(), 1);
        assert!(!r.source_preset_exact);
        // --le-preset wins over the profile's
        let (r, _) = stream_request(&LeRequest { preset: Some("24_2_2".into()), ..le });
        assert_eq!(r.preset_order, ["24_2_2"]);
    }

    #[test]
    fn auto_adds_the_microphone_at_once_and_removes_it_after_a_pause() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut a = LeAutoMic::default();
        // Nobody records, no microphone: nothing to do
        assert_eq!(a.switch(false, false, at(0)), None);
        // An app records: added at once
        assert_eq!(a.switch(false, true, at(100)), Some(true));
        assert_eq!(a.switch(true, true, at(200)), None);
        // It stops: removed only after LE_AUTO_IDLE
        assert_eq!(a.switch(true, false, at(1000)), None);
        assert_eq!(a.switch(true, false, at(2000)), None);
        // It records again meanwhile: the pause starts over
        assert_eq!(a.switch(true, true, at(2500)), None);
        let quiet = 3000;
        assert_eq!(a.switch(true, false, at(quiet)), None);
        let idle = LE_AUTO_IDLE.as_millis() as u64;
        assert_eq!(a.switch(true, false, at(quiet + idle - 1)), None);
        assert_eq!(a.switch(true, false, at(quiet + idle)), Some(false));
        // Removed: nothing more until an app records again
        assert_eq!(a.switch(false, false, at(quiet + idle + 5000)), None);
        assert_eq!(a.switch(false, true, at(quiet + idle + 6000)), Some(true));
    }

    #[test]
    fn the_microphone_target_is_checked_before_the_stream() {
        assert_eq!(le_mic_target(false, Some("CABLE"), &SourceRequest::TestTone), Ok(None));
        assert_eq!(
            le_mic_target(true, Some("out\\mic.wav"), &SourceRequest::TestTone),
            Ok(Some(MicTarget::Wav("out\\mic.wav".into())))
        );
        // The captured device: refused, as for a classic device
        let id = "{0.0.0.00000000}.{not-a-device}";
        let virt = SourceRequest::VirtualDevice { id: id.into(), name: "CABLE".into(), auto_switch: true };
        assert_eq!(le_mic_target(true, Some(id), &virt), Err(Msg::new("error.headset_mic_loop")));
    }

    #[test]
    fn the_decode_thread_pushes_into_the_voice_link_queue() {
        let (producer, mut consumer) = voice_link::pcm_channel(4);
        let mut out = ProducerOut { out: producer, remote: Some((Arc::default(), 16_000)) };
        out.push(&[1, 2, 3]);
        out.push(&[4, 5]);
        let mut got = [0i16; 4];
        assert_eq!(consumer.pop(&mut got), 4);
        assert_eq!(got, [1, 2, 3, 4]);
        // The one that did not fit is the queue's overflow
        assert_eq!(consumer.stats().overflow, 1);
    }

    #[test]
    fn a_wav_microphone_is_written_through_the_voice_link() {
        let path = std::env::temp_dir().join(format!("kikulink-le-mic-{}.wav", std::process::id()));
        let (_producer, consumer) = rtrb::RingBuffer::new(8);
        let rx = LeRxHandle {
            consumer,
            streams: vec![media_queue::LeRxStream { device_id: 0, cis_id: 0, ase_id: 3, channels: 1, octets: 40 }],
            sample_rate: 16000,
            frame_us: 10000,
            preset: "16_2_1".into(),
            vendor: None,
            stats: Arc::default(),
        };
        let mic = LeMicPath::start(rx, &MicTarget::Wav(path.clone()), voice_link::MicDsp::new(), None).unwrap();
        assert_eq!(mic.rate(), 16000);
        let status = mic.status();
        assert_eq!((status.codec.as_str(), status.link.as_str(), status.rate), ("lc3", "le", 16000));
        assert!(status.mic_device_id.is_empty());
        assert_eq!(mic.stop().frames_out, 0);
        let bytes = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!((&bytes[0..4], bytes.len()), (&b"RIFF"[..], 44));
    }
}
