//! The resident mode: the core service, the IPC server for the UI, and the
//! tray icon with its own native menu (opens at once, without the UI:
//! profiles to connect, disconnect, open the app, exit). Left click opens
//! the UI's flyout.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use bt_host::HciCapture;
use ipc::{
    AclPacket, EncodeLoad, Event, IsoCounters, LinkCounters, LinkSample, LinkTotals, MicRenderCounters, MicSample,
    SinkSample, VoiceRxCounters,
};
use kikulink_core::{Service, ServiceOptions};

use crate::state::{link_details, remote_chip};
use std::os::windows::process::CommandExt;
use std::process::Stdio;
use tao::event::{Event as TaoEvent, StartCause};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::platform::run_return::EventLoopExtRunReturn;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use win_sys::notify::{Balloon, BalloonIcon, ClickAction, TrayNotifier};

use crate::state::{BalloonRequest, CoreState, TrayView};

/// Profiles listed in the tray menu (as v1)
pub(crate) const TRAY_PROFILES: usize = 10;

enum UserEvent {
    Tray(TrayView),
    Menu(String),
    Click,
    QuickSettingsOpened,
    Balloon(BalloonRequest),
    Restart,
    Quit,
}

/// Starts the UI (kikulink.exe next to us), `arg` saying what it opens; a
/// running UI gets it instead
fn launch_ui(arg: Option<&str>) {
    let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())) else { return };
    let ui = dir.join("kikulink.exe");
    if !ui.exists() {
        tracing::warn!("UI not found: {}", ui.display());
        return;
    }
    let mut cmd = std::process::Command::new(ui);
    cmd.args(arg);
    if let Err(e) = cmd.spawn() {
        tracing::warn!("cannot start the UI: {e}");
    }
}

fn tr(lang: &str, key: &str, default: &str) -> String {
    kikulink_core::messages::translate(lang, key, default)
}

/// The tray menu's noise control (AirPods, #595): a heading that cannot be
/// chosen, then each listening mode
pub(crate) struct NoiseMenu {
    pub title: String,
    pub modes: Vec<NoiseItem>,
}

/// A listening mode in the tray menu: "noise:<i>" of `TrayView::noise_modes`,
/// checked when in force
pub(crate) struct NoiseItem {
    pub id: String,
    pub label: String,
    pub checked: bool,
}

/// None when the earbuds offer no listening modes
pub(crate) fn noise_menu(view: &TrayView) -> Option<NoiseMenu> {
    if view.noise_modes.is_empty() {
        return None;
    }
    let lang = view.language.as_str();
    let modes = view.noise_modes.iter().enumerate().map(|(i, &m)| {
        let (key, default) = match m {
            ipc::NoiseMode::Off => ("ui.home.noise_off", "Off"),
            ipc::NoiseMode::NoiseCancellation => ("ui.home.noise_cancellation", "Noise cancellation"),
            ipc::NoiseMode::Transparency => ("ui.home.noise_transparency", "Transparency"),
            ipc::NoiseMode::Adaptive => ("ui.home.noise_adaptive", "Adaptive"),
        };
        NoiseItem { id: format!("noise:{i}"), label: tr(lang, key, default), checked: view.noise == Some(m) }
    });
    Some(NoiseMenu { title: tr(lang, "ui.home.noise_control", "Noise control"), modes: modes.collect() })
}

/// The listening mode a "noise:<i>" menu item stands for
pub(crate) fn noise_mode_of(view: &TrayView, id: &str) -> Option<ipc::NoiseMode> {
    let i = id.strip_prefix("noise:")?.parse::<usize>().ok()?;
    view.noise_modes.get(i).copied()
}

fn build_menu(view: &TrayView) -> Menu {
    let lang = view.language.as_str();
    let menu = Menu::new();
    let _ = menu.append(&MenuItem::with_id("open", tr(lang, "tray.open", "Open KikuLink"), true, None));
    let _ = menu.append(&PredefinedMenuItem::separator());
    // Each by its device (issue #86: profile names are not shown)
    for (i, (name, label)) in view.profiles.iter().zip(&view.labels).take(TRAY_PROFILES).enumerate() {
        let active = view.streaming && view.active_profile.as_deref() == Some(name.as_str());
        let _ = menu.append(&CheckMenuItem::with_id(format!("profile:{i}"), label, true, active, None));
    }
    if !view.profiles.is_empty() {
        let _ = menu.append(&PredefinedMenuItem::separator());
    }
    if let Some(noise) = noise_menu(view) {
        let _ = menu.append(&MenuItem::with_id("noise", noise.title, false, None));
        for m in noise.modes {
            let _ = menu.append(&CheckMenuItem::with_id(m.id, m.label, true, m.checked, None));
        }
        let _ = menu.append(&PredefinedMenuItem::separator());
    }
    let _ =
        menu.append(&MenuItem::with_id("disconnect", tr(lang, "tray.disconnect", "Disconnect"), view.streaming, None));
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&MenuItem::with_id("exit", tr(lang, "tray.exit", "Exit"), true, None));
    menu
}

/// The sampler's tick: link samples 4 times a second while a UI subscribes
const SAMPLE: Duration = Duration::from_millis(250);
/// The rear core's link samples kept for classic.link (as many as the
/// link quality looks back)
const RECENT_LINK: usize = 40;
/// Ticks between the flow's audio rates and receiver test updates (1 s)
const RATE_TICKS: u64 = 4;
/// Ticks between capture size updates (2 s)
const CAPTURE_TICKS: u64 = 8;

/// The ISO counters of an LE Audio (experimental) stream on `cis` CIS
fn iso_counters(cis: u32, s: &bt_host::LeStreamStats) -> IsoCounters {
    IsoCounters {
        cis,
        sdu_sets: s.sets_sent,
        silence: s.silence_sets,
        underruns: s.underruns,
        dropped: s.overflows,
        prefill: s.prefill,
        transport_latency_us: (s.transport_latency_us > 0).then_some(s.transport_latency_us),
    }
}

/// The counters a link sample works with (those of the last one)
#[derive(Debug, Clone, Copy)]
struct SampleCounters {
    at: Instant,
    totals: LinkTotals,
    /// LinkStats::acl_packets_sent
    acl_packets: u64,
    encode: bt_host::EncodeTotals,
    /// An LE Audio stream's bytes and SDUs sent
    le_sent: Option<(u64, u64)>,
}

/// An LE Audio stream on `cis` CIS and its sender's counters
type LeSending = (u32, bt_host::LeStreamStats);

/// The encoder's time between two samples; None when nothing was encoded
fn encode_load(prev: &bt_host::EncodeTotals, now: &bt_host::EncodeTotals, peak_ns: u64) -> Option<Box<EncodeLoad>> {
    let calls = now.calls.saturating_sub(prev.calls);
    let busy = now.busy_ns.saturating_sub(prev.busy_ns) as f64;
    let audio = now.audio_ns.saturating_sub(prev.audio_ns);
    (calls > 0 && audio > 0).then(|| {
        Box::new(EncodeLoad {
            load: busy / audio as f64,
            avg_us: busy / calls as f64 / 1000.0,
            max_us: peak_ns as f64 / 1000.0,
        })
    })
}

impl SampleCounters {
    fn now(stats: &bt_host::LinkStats, le: Option<&LeSending>, at: Instant) -> SampleCounters {
        SampleCounters {
            at,
            totals: crate::state::link_totals(stats).0,
            acl_packets: stats.acl_packets_sent.load(Ordering::Relaxed),
            encode: stats.encode.totals(),
            le_sent: le.map(|(_, s)| (s.bytes_sent, s.sdus_sent)),
        }
    }
}

/// Inputs for building a microphone telemetry slice (`VoiceRxCounters` + `MicSample`).
#[derive(Debug, Clone)]
struct MicProbe {
    status: ipc::VoiceStatus,
    le_rx: Option<pipeline::le_rx::MicCounters>,
    level: Option<pipeline::mic_monitor::MicLevelWindow>,
    render: Option<kikulink_core::RenderStats>,
}

fn mic_sample(
    probe: Option<&MicProbe>,
    stats: &bt_host::LinkStats,
) -> (Option<VoiceRxCounters>, Option<Box<MicSample>>) {
    let Some(p) = probe else {
        return (None, None);
    };
    let is_le = p.status.link == "le";
    let (packets, bad_packets, decoded_frames, concealed_frames, rx_overflow, late_sdus, jitter_resyncs, decode_errors) =
        if is_le {
            let c = p.le_rx.unwrap_or_default();
            (
                c.sdus,
                c.late.saturating_add(c.errors),
                c.decoded,
                c.concealed,
                0,
                Some(c.late),
                Some(c.resyncs),
                Some(c.errors),
            )
        } else {
            (
                stats.voice_rx_packets.load(Ordering::Relaxed),
                stats.voice_rx_bad.load(Ordering::Relaxed),
                stats.voice_rx_decoded.load(Ordering::Relaxed),
                stats.voice_rx_concealed.load(Ordering::Relaxed),
                stats.voice_rx_overflow.load(Ordering::Relaxed),
                None,
                None,
                None,
            )
        };
    let vr_packets = if is_le { packets.max(decoded_frames.saturating_add(concealed_frames)) } else { packets };
    let voice_rx = Some(VoiceRxCounters { packets: vr_packets, bad: bad_packets, concealed: concealed_frames });
    let render_queued_ms =
        p.render.filter(|_| p.status.rate > 0).map(|r| (r.queued as f64 * 1000.0) / f64::from(p.status.rate));
    let render = p.render.map(|r| MicRenderCounters {
        frames_written: r.frames_written,
        silence_frames: r.silence_frames,
        underruns: r.underruns,
        overflow: r.overflow,
        drift_dropped: r.dropped,
        drift_duplicated: r.duplicated,
    });
    let sample = MicSample {
        link: p.status.link.clone(),
        codec: p.status.codec.clone(),
        rate: p.status.rate,
        packets,
        bad_packets,
        decoded_frames,
        concealed_frames,
        rx_overflow,
        late_sdus,
        jitter_resyncs,
        decode_errors,
        peak_db: p.level.map(|l| l.peak_db),
        rms_db: p.level.map(|l| l.rms_db),
        clipped_samples: p.level.map_or(0, |l| l.clipped),
        render_queued_ms,
        render,
    };
    (voice_rx, Some(Box::new(sample)))
}

/// A link sample from the counters now and those of the last sample; `le`:
/// an LE Audio stream's counters (the rates are its SDUs', drops its sets
/// dropped and send errors, the A2DP media figures 0 / None);
/// `voice`: A2DP suspended for a classic device's call link: the media
/// figures are its SCO payloads, and what only an ACL stream has (airtime,
/// the send queue, the adapter's backlog, the A2DP encoder, the device's
/// delay) is None
#[allow(clippy::too_many_arguments)]
fn link_sample(
    time_ms: u64,
    stats: &bt_host::LinkStats,
    last: Option<SampleCounters>,
    now: Instant,
    source_rate: u32,
    le: Option<LeSending>,
    voice: bool,
    mic: Option<&MicProbe>,
) -> (LinkSample, SampleCounters) {
    let iso = le.as_ref().map(|(cis, s)| iso_counters(*cis, s));
    let le_sent = le.as_ref().map(|(_, s)| (s.bytes_sent, s.sdus_sent));
    let (total, start, starts) = crate::state::link_totals(stats);
    let acl_packets = stats.acl_packets_sent.load(Ordering::Relaxed);
    let encode_totals = stats.encode.totals();
    let encode_peak = stats.encode.peak_ns.take();
    let encode = last.and_then(|prev| encode_load(&prev.encode, &encode_totals, encode_peak)).filter(|_| !voice);
    let (bps, pps, acl_ps) = match last {
        Some(prev) => {
            let dt = now.duration_since(prev.at).as_secs_f64().max(0.001);
            let d = total.since(&prev.totals);
            let acl = acl_packets.saturating_sub(prev.acl_packets);
            (d.bytes as f64 / dt, d.packets as f64 / dt, acl as f64 / dt)
        }
        None => (0.0, 0.0, 0.0),
    };
    let link = stats.link();
    // The ACL airtime only for ACL packets
    let air =
        kikulink_core::link::airtime_on(pps, bps, link.remote_features.as_ref()).filter(|_| !voice && iso.is_none());
    // LE Audio: what its sender handed the adapter (issue #86: Link
    // Quality showed nothing while LE Audio streamed)
    let (bps, pps) = match (le_sent, last.and_then(|p| p.le_sent.map(|s| (p.at, s)))) {
        (Some((bytes, sdus)), Some((at, (prev_bytes, prev_sdus)))) => {
            let dt = now.duration_since(at).as_secs_f64().max(0.001);
            (bytes.saturating_sub(prev_bytes) as f64 / dt, sdus.saturating_sub(prev_sdus) as f64 / dt)
        }
        (Some(_), None) => (0.0, 0.0),
        (None, _) => (bps, pps),
    };
    let mut since = total.since(&start);
    if let Some((_, s)) = &le {
        since.dropped = s.overflows + s.send_errors;
    }
    let radio = stats.radio();
    // The most the controller held since the last sample: while an A2DP
    // stream sends
    let backlog = stats.controller_backlog_peak.take();
    let a2dp = iso.is_none() && source_rate > 0 && !voice;
    let (voice_rx, mic) = mic_sample(mic, stats);
    let sample = LinkSample {
        time_ms,
        rssi: radio.rssi,
        afh_in_use: radio.afh_in_use,
        afh_usable: radio.afh_usable,
        afh_avoided: radio.afh_avoided,
        afh_map: radio.afh_map.map(|m| m.to_vec()),
        bytes_per_second: bps,
        packets_per_second: pps,
        queue_depth: if iso.is_some() || voice { 0 } else { stats.queue_depth.load(Ordering::Relaxed) },
        dropped: since.dropped,
        capture_dropped: since.capture_dropped,
        airtime: air.map_or(0.0, |a| kikulink_core::link::effective_airtime(a, link.failed_contacts_per_second)),
        avg_packet_bytes: air.map(|a| a.avg_packet_bytes),
        acl_packet: air.map(|a| AclPacket {
            name: a.packet.into(),
            slots: a.slots,
            from_features: Some(a.from_features),
        }),
        bandwidth_share: air.map(|a| a.bandwidth_share),
        queue_capacity: (iso.is_none() && !voice).then_some(bt_host::stats::MEDIA_QUEUE_PACKETS as u32),
        // With the audio held back unencoded (developer mode), which waits
        // for the radio as well
        queue_ms: (iso.is_none() && !voice)
            .then(|| stats.queue_wait_ms.load(Ordering::Relaxed) + stats.held_ms.load(Ordering::Relaxed)),
        encode,
        sink_delay_ms: if iso.is_some() || voice { None } else { stats.sink_delay().map(|d| d.as_secs_f64() * 1000.0) },
        source_rate: Some(source_rate),
        counters: Some(LinkCounters { total, stream_start: start, stream_starts: starts }),
        iso,
        controller_backlog: a2dp.then_some(backlog as u32),
        controller_backlog_ms: a2dp.then(|| kikulink_core::link::backlog_ms(backlog, acl_ps)).flatten(),
        remote_chip: remote_chip(&link).map(Box::new),
        link_details: link_details(&link).map(Box::new),
        capture_discontinuities: Some(since.capture_discontinuities),
        capture_lost: Some(since.capture_lost),
        capture_period_ms: match stats.capture_period_us.load(Ordering::Relaxed) {
            0 => None,
            us => Some(f64::from(us) / 1000.0),
        },
        voice: voice.then_some(true),
        voice_rx,
        mic,
        sink: None,
    };
    (sample, SampleCounters { at: now, totals: total, acl_packets, encode: encode_totals, le_sent })
}

/// The A2DP sink tool's counters a sample works with (those of the last one)
#[derive(Debug, Clone, Copy)]
struct SinkCounters {
    at: Instant,
    packets: u64,
    bytes: u64,
}

/// The sink tool's part of a link sample from its reception now and the
/// counters of the last sample. The air time is estimated as the sending
/// side's (crate link::airtime_on): the average packet received on the
/// smallest packet type that carries it among those the source's features
/// allow (EDR 3 Mbps while they are not known), with our reply slot.
/// Packets the source sent again, and those that never arrived, are not
/// seen here, so the real share can be higher.
fn sink_sample(
    r: &kikulink_core::sink::Reception,
    last: Option<SinkCounters>,
    now: Instant,
) -> (SinkSample, SinkCounters) {
    let (bps, pps) = match last {
        Some(prev) => {
            let dt = now.duration_since(prev.at).as_secs_f64().max(0.001);
            (r.bytes.saturating_sub(prev.bytes) as f64 / dt, r.packets.saturating_sub(prev.packets) as f64 / dt)
        }
        None => (0.0, 0.0),
    };
    let air = kikulink_core::link::airtime_on(pps, bps, r.radio.features.as_ref());
    let s = SinkSample {
        bytes_per_second: bps,
        packets_per_second: pps,
        packets: r.report.packets,
        lost: r.report.lost,
        late: r.report.late,
        errors: r.report.errors,
        buffer_ms: r.report.buffer_ms,
        drift_ppm: r.report.drift_ppm,
        rssi: r.radio.rssi,
        afh_in_use: r.radio.afh_in_use,
        afh_map: r.radio.afh_map.map(|m| m.to_vec()),
        airtime: air.map(|a| a.airtime),
        acl_packet: air.map(|a| AclPacket {
            name: a.packet.into(),
            slots: a.slots,
            from_features: Some(a.from_features),
        }),
        same_adapter: r.same_adapter,
    };
    (s, SinkCounters { at: now, packets: r.packets, bytes: r.bytes })
}

/// Link samples while a UI subscribes (with the A2DP sink tool's reception
/// while it is on); every second the stream's rates (the
/// flow's Audio step) and the receiver test's state; every two seconds the
/// HCI capture's size
pub(crate) async fn sampler(state: Arc<CoreState>) {
    let stats = state.service.stats();
    let mut tick = tokio::time::interval(SAMPLE);
    let mut last_link: Option<SampleCounters> = None;
    let mut last_sink: Option<SinkCounters> = None;
    let mut last_rates: Option<(Instant, LinkTotals)> = None;
    let mut n: u64 = 0;
    // While nobody subscribes, the sampler only keeps the 1 s rates and the
    // capture bookkeeping: hold the tick at 1 s instead of waking 4 times a
    // second for work nobody reads (the rates/capture cadence stretches with
    // it, which only delays a stale snapshot's refresh). Starts true: the
    // interval begins at SAMPLE, so the first unsubscribed pass slows it.
    let mut subscribed = true;
    loop {
        tick.tick().await;
        n += 1;
        let now = Instant::now();
        if n.is_multiple_of(RATE_TICKS) {
            let (mut total, _, _) = crate::state::link_totals(&stats);
            // LE Audio: its sender's SDUs, not the A2DP counters (they stood
            // still, and the flow's Audio step warned "no packets sent")
            let le = state.with_snapshot(|s| s.stream.info.as_ref().is_some_and(|i| i.le.is_some()));
            if let Some(h) = state.service.host().filter(|_| le) {
                let s = h.le_stream_stats();
                total.packets = s.sdus_sent;
                total.bytes = s.bytes_sent;
            }
            if let Some((t, prev)) = last_rates {
                let d = total.since(&prev);
                let secs = now.duration_since(t).as_secs_f64();
                state.set_rates(Some(kikulink_core::link::audio_rates(d.packets, d.bytes, d.capture_frames, secs)));
            }
            last_rates = Some((now, total));
            state.publish_receiver();
        }
        if n.is_multiple_of(CAPTURE_TICKS) {
            state.refresh_capture();
            state.expire_verbose();
            // Re-evaluate AC/battery transitions cleanly with zero work when unchanged.
            crate::processes::apply_effective_tuning(&state, false);
        }
        // ABR: the bit rate and SBC bitpool as they move
        state.apply_live_codec(stats.live_codec());
        // The bit rate lowered while the link is slow after a voice link
        let slow = stats.slow_link.load(std::sync::atomic::Ordering::Acquire);
        state.apply_slow_link(stats.live_codec().filter(|_| slow).map(|l| l.bitrate_kbps));
        // Classic surround's rear core samples its link always: the main
        // core shows its quality (classic.link)
        let rear = crate::classic::is_rear_core();
        if !state.link_subscribed() && !rear {
            if subscribed {
                subscribed = false;
                // A fresh interval (tokio's Interval has no set_period):
                // its first tick is immediate, which only re-runs the cheap
                // bookkeeping below once
                tick = tokio::time::interval(Duration::from_secs(1));
                n = 0;
            }
            last_link = None;
            last_sink = None;
            continue;
        }
        if !subscribed {
            subscribed = true;
            tick = tokio::time::interval(SAMPLE);
            n = 0;
        }
        // The A2DP sink tool (developer mode), with or without a stream
        let sink = state.service.sink_reception().map(|r| {
            let (s, counters) = sink_sample(&r, last_sink, now);
            last_sink = Some(counters);
            Box::new(s)
        });
        if sink.is_none() {
            last_sink = None;
        }
        let (source_rate, le_cis, voice, voice_status) =
            state.with_snapshot(|s| match (&s.stream.state, &s.stream.info) {
                (ipc::StreamState::Streaming, Some(i)) => {
                    let call = s.stream.voice.as_ref().filter(|v| v.link == "hfp");
                    // The uplink captures at the call link's rate
                    (
                        call.map_or(i.source_sample_rate, |v| v.rate),
                        i.le.as_ref().map(|l| l.cis),
                        call.is_some(),
                        s.stream.voice.clone(),
                    )
                }
                _ => (0, None, false, None),
            });
        // LE Audio (experimental): the sender's counters
        let le = le_cis.and_then(|cis| state.service.host().map(|h| (cis, h.le_stream_stats())));
        let mic_probe = if last_link.is_none() {
            pipeline::mic_monitor::clear_level_window();
            None
        } else {
            let level = pipeline::mic_monitor::take_level_window();
            voice_status.map(|status| MicProbe {
                le_rx: (status.link == "le").then(pipeline::le_rx::running_counters).flatten(),
                render: state.service.mic_render_stats(),
                level,
                status,
            })
        };
        // A new subscription: no rate without the last counters, and a 0 would
        // show as a dip in the charts
        if last_link.is_none() {
            last_link = Some(SampleCounters::now(&stats, le.as_ref(), now));
            // The backlog peak from before the subscription
            stats.controller_backlog_peak.take();
            continue;
        }
        let time_ms = state.started.elapsed().as_millis() as u64;
        let (mut sample, counters) =
            link_sample(time_ms, &stats, last_link, now, source_rate, le, voice, mic_probe.as_ref());
        last_link = Some(counters);
        sample.sink = sink;
        if rear {
            let mut r = state.recent_link.lock().unwrap_or_else(|e| e.into_inner());
            r.push_back(sample.clone());
            while r.len() > RECENT_LINK {
                r.pop_front();
            }
        }
        state.publish(Event::Link(sample));
    }
}

/// Quiet time after a change to Windows' audio devices before they are read
const AUDIO_ENDPOINTS_SETTLE: Duration = Duration::from_millis(500);

/// How often the core looks whether v1 runs
const V1_CHECK: Duration = Duration::from_secs(3);

/// How long the start waits for v1 to exit when asked
const V1_EXIT_WAIT: Duration = Duration::from_secs(10);

/// v2 replaces v1 like a newer version: a running v1 is asked to exit (and
/// waited for, so that the adapter is free), then v1's mutex is held so
/// that a v1 started later quits at once. None if v1 still runs (it did not
/// exit, or runs elevated): [`watch_v1`] then takes the mutex once it exits.
pub(crate) fn replace_v1() -> Option<win_sys::single_instance::SingleInstance> {
    use win_sys::single_instance::{SingleInstance, V1_MUTEX_NAME, ask_v1_to_exit, is_held};
    if is_held(V1_MUTEX_NAME) {
        let asked = ask_v1_to_exit();
        tracing::info!("A2DPWB v1 runs: asked {asked} window(s) to exit");
        let until = Instant::now() + V1_EXIT_WAIT;
        while is_held(V1_MUTEX_NAME) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    match SingleInstance::acquire(V1_MUTEX_NAME) {
        Ok(Some(g)) => Some(g),
        Ok(None) => {
            tracing::warn!("A2DPWB v1 still runs: it may hold the Bluetooth adapter");
            None
        }
        Err(e) => {
            tracing::warn!("v1 mutex: {e}");
            None
        }
    }
}

/// How long the start waits for a 2.0.x core to exit when asked (it stops
/// its stream and releases the adapter first)
const OLD_CORE_EXIT_WAIT: Duration = Duration::from_secs(8);

/// How often the core tries to take the 2.0.x core's mutex while it could
/// not (the old core did not exit when asked)
const OLD_CORE_CHECK: Duration = Duration::from_secs(5);

/// A 2.0.x core (A2DPWB) that runs is asked to exit, like `--quit` does,
/// and waited for; then its mutex is held too, so that a 2.0.x core started
/// later (an old shortcut) quits at once and its UI talks to this core over
/// the old pipe name. None if it still runs: [`hold_old_core_mutex`] takes
/// the mutex once it has exited.
pub(crate) fn replace_old_core() -> Option<win_sys::single_instance::SingleInstance> {
    crate::quit::stop_old_core(OLD_CORE_EXIT_WAIT);
    match win_sys::single_instance::SingleInstance::acquire(&ipc::old_core_mutex_name()) {
        Ok(g) => g,
        Err(e) => {
            tracing::warn!("2.0.x core mutex: {e}");
            None
        }
    }
}

/// Takes the 2.0.x core's mutex once it is free and holds it from then on
pub(crate) async fn hold_old_core_mutex() {
    let name = ipc::old_core_mutex_name();
    let mut tick = tokio::time::interval(OLD_CORE_CHECK);
    loop {
        tick.tick().await;
        if let Ok(Some(guard)) = win_sys::single_instance::SingleInstance::acquire(&name) {
            tracing::info!("the 2.0.x core has exited: {name} is held now");
            std::future::pending::<()>().await;
            drop(guard);
        }
    }
}

/// While v1 still runs (it did not exit when asked): the UI asks the user to
/// exit it. Once it has exited, v1's mutex is taken and held from then on.
pub(crate) async fn watch_v1(state: Arc<CoreState>) {
    use win_sys::single_instance::{SingleInstance, V1_MUTEX_NAME};
    let mut tick = tokio::time::interval(V1_CHECK);
    loop {
        tick.tick().await;
        if let Ok(Some(guard)) = SingleInstance::acquire(V1_MUTEX_NAME) {
            state.set_v1_running(false);
            // Held for as long as the core runs
            std::future::pending::<()>().await;
            drop(guard);
        }
        state.set_v1_running(true);
    }
}

/// Windows' audio devices: the cables there at start, then every change
/// (a cable installed by its own setup, outside KikuLink), a burst of
/// them (one install adds several devices) taken as one
pub(crate) fn watch_audio_endpoints(state: &Arc<CoreState>) {
    if let Ok(devices) = session_host::devices::render_devices() {
        state.watch_cables(&devices);
    }
    let (tx, rx) = mpsc::channel::<()>();
    // In this process, or in the session agent (watched again by each new one)
    let _watch = match session_host::endpoints::watch_endpoints(move || {
        let _ = tx.send(());
    }) {
        Ok(w) => w,
        Err(e) => {
            tracing::warn!("audio endpoints: not watched: {e}");
            return;
        }
    };
    while rx.recv().is_ok() {
        while rx.recv_timeout(AUDIO_ENDPOINTS_SETTLE).is_ok() {}
        tracing::debug!("audio endpoints changed");
        state.audio_endpoints_changed();
    }
}

/// Coalesces a burst of Windows PnP callbacks (a composite USB dongle fires
/// multiple interface arrival/removal events within tens of milliseconds)
const WIRELESS_SETTLE: Duration = Duration::from_millis(400);
/// Lightweight poll for connected 2.4 GHz Wi-Fi channel changes (`wlan::survey`,
/// no active RF scan and no Windows Location prompt), Windows Bluetooth switch
/// toggles, and active adapter switches
const WIRELESS_POLL_INTERVAL: Duration = Duration::from_secs(3);

/// Keeps `Snapshot.wireless_audit` and AFH channel avoidance updated in real
/// time:
/// - Instant PnP notifications (`CM_Register_Notification`) for USB devices,
///   USB hubs, and Windows Bluetooth radios
/// - The whole audit again every 3 s, so a change no notification reported
///   (a hub's removal taking its subtree, a driver that sends none) still
///   shows up, and 2.4 GHz Wi-Fi channel changes re-classify AFH at once
pub(crate) fn watch_wireless_environment(state: &Arc<CoreState>) {
    let _ = state.refresh_wireless_audit();

    let (tx, rx) = mpsc::channel::<()>();
    let watch = match win_sys::wireless_audit::WirelessDeviceWatch::new(move || {
        let _ = tx.send(());
    }) {
        Ok(w) => Some(w),
        Err(e) => {
            tracing::warn!("wireless watch: PnP notifications unavailable ({e}); using periodic fallback");
            None
        }
    };

    let Some(_watch) = watch else {
        loop {
            std::thread::sleep(Duration::from_secs(5));
            let _ = state.refresh_wireless_audit();
        }
    };

    loop {
        match rx.recv_timeout(WIRELESS_POLL_INTERVAL) {
            // A PnP change: the burst of interface events settles first
            Ok(()) => {
                while rx.recv_timeout(WIRELESS_SETTLE).is_ok() {}
                tracing::debug!("wireless watch: USB/Bluetooth PnP change detected");
            }
            // Nothing reported: the audit still runs, as a safety net for the
            // notifications a hub, a driver or a WSL session can swallow
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        // Publishes only a report that changed (and re-classifies AFH when the
        // 2.4 GHz Wi-Fi channels did)
        state.refresh_wireless_audit();
    }
}

/// A notification's level as the toast's icon shows it
fn balloon_icon(level: session_host::shell::BalloonLevel) -> BalloonIcon {
    match level {
        session_host::shell::BalloonLevel::Info => BalloonIcon::Info,
        session_host::shell::BalloonLevel::Warning => BalloonIcon::Warning,
        session_host::shell::BalloonLevel::Error => BalloonIcon::Error,
    }
}

/// Shows a balloon from the core (tray thread)
fn show_balloon(notifier: &TrayNotifier, b: BalloonRequest) {
    let balloon = Balloon {
        title: b.title,
        text: b.text,
        icon: balloon_icon(b.level),
        on_click: b.url.map(ClickAction::OpenUrl),
    };
    if let Err(e) = notifier.show(balloon) {
        tracing::warn!("tray balloon: {e}");
    }
}

/// The resident core's exit code when the service add-on is installed:
/// the service hosts the core, this one does not start
pub const EXIT_SERVICE_HOSTS: i32 = 6;

/// Whether the service add-on hosts the core, so that this per-user core
/// must not start the Bluetooth stack: any installed service (running or
/// not, even one that needs an update or a repair), never for a test
/// instance (which has pipes and an adapter of its own)
pub(crate) fn service_hosts_core(state: &ipc::service_state::ServiceState, test_instance: bool) -> bool {
    !test_instance && matches!(state, ipc::service_state::ServiceState::Installed { .. })
}

/// Windows does not throttle the core (win_sys::qos): as a service it
/// would otherwise get too little CPU time for its USB traffic, and audio
/// would drop out
pub(crate) fn run_at_full_speed() {
    match win_sys::qos::run_at_full_speed() {
        Ok(()) => tracing::info!("power throttling: off for this process"),
        Err(e) => tracing::warn!("power throttling: could not be turned off: {e}"),
    }
}

/// How long a core started again after a restore or reset waits for the
/// one before it to exit (it releases the adapter first)
const RESTART_WAIT: Duration = Duration::from_secs(30);

/// This user's core mutex. `restarted` (crate::settings_backup::start_again):
/// the core before this one is still exiting, so the mutex is tried again
/// until it has.
fn acquire_instance(restarted: bool) -> Result<Option<win_sys::single_instance::SingleInstance>, String> {
    let started = Instant::now();
    loop {
        let got =
            win_sys::single_instance::SingleInstance::acquire(&ipc::core_mutex_name()).map_err(|e| e.to_string())?;
        if got.is_some() || !restarted || started.elapsed() >= RESTART_WAIT {
            return Ok(got);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

pub fn run(args: &[String]) -> i32 {
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

    let background = args.iter().any(|a| a == "--background" || a == "--minimized");
    if let Some(pos) = args.iter().position(|a| a == "--after-restart")
        && let Some(pid_str) = args.get(pos + 1)
        && let Ok(old_pid) = pid_str.parse::<u32>()
    {
        for _ in 0..200 {
            let still_running = win_sys::process::processes().is_ok_and(|list| list.iter().any(|p| p.pid == old_pid));
            if !still_running {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }
    // The service and a per-user core never share the adapter. The Run
    // value and the UI's start of this core end here; the service's agent
    // shows the tray instead.
    let test_instance = ipc::service_state::test_instance();
    if !test_instance && service_hosts_core(&ipc::service_state::service_state(), test_instance) {
        tracing::info!("the service is installed: this core does not start");
        return EXIT_SERVICE_HOSTS;
    }
    run_at_full_speed();
    let restarted = args.iter().any(|a| a == crate::settings_backup::RESTARTED_ARG);
    let instance = match acquire_instance(restarted) {
        Ok(Some(g)) => g,
        Ok(None) => {
            // Already running: a start from the shortcut opens the UI
            tracing::info!("the core runs already");
            if !background {
                launch_ui(None);
            }
            return 0;
        }
        Err(e) => {
            tracing::error!("single instance check failed: {e}");
            return 1;
        }
    };
    // Before the service starts, so that a 2.0.x core has released the
    // adapter
    let old_core_guard = replace_old_core();
    let holds_old_core_mutex = old_core_guard.is_some();
    // Before the service starts, so that v1 has released the adapter. A
    // development instance (KIKULINK_INSTANCE) leaves v1 alone.
    let replaces_v1 = ipc::instance_suffix().is_empty();
    let v1_guard = if replaces_v1 { replace_v1() } else { None };
    let watches_v1 = replaces_v1 && v1_guard.is_none();
    let mut event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let (tx, rx) = mpsc::channel();
    let capture = HciCapture::new();
    crate::know_saved_names(&capture, &kikulink_core::paths::config_dir());
    // Now that the 2.0.x core and v1 have been stopped: moves their folder
    // if the first call (main, before the log) had to leave it. This
    // process holds their mutexes itself now, which the check would take
    // for the old program; while one of them still runs the folder waits
    // for the next start.
    if holds_old_core_mutex && !watches_v1 {
        kikulink_core::paths::old_apps_stopped();
    }
    let config_dir = kikulink_core::paths::config_dir();
    if let Some(note) = kikulink_core::paths::take_folder_note() {
        tracing::info!("{note}");
    }
    let service = Arc::new(Service::new(
        ServiceOptions { config_dir, hci_tcp: None, capture, afh: None, usb: Default::default() },
        tx,
    ));
    // Keyboards and mice (experimental): this executable is the guard that
    // releases held keys if the core dies
    if let Ok(exe) = std::env::current_exe() {
        service.enable_hid_guard(exe);
    }
    let state = {
        let (p1, p2, p3) = (proxy.clone(), proxy.clone(), proxy.clone());
        CoreState::new(
            service.clone(),
            Box::new(move |v| {
                let _ = p1.send_event(UserEvent::Tray(v));
            }),
            Box::new(move || {
                let _ = p2.send_event(UserEvent::Quit);
            }),
            Box::new(move |b| {
                let _ = p3.send_event(UserEvent::Balloon(b));
            }),
        )
    };
    // Classic surround's rear core quits with the core that started it
    crate::classic::watch_parent(&state);
    // A missing Run value, v1's, or one naming a copy of the core that is gone
    if !crate::classic::is_rear_core() {
        state.refresh_autostart(replaces_v1);
    }
    // Settings > Shortcut keys
    state.apply_hotkeys();
    // Low-latency mode and OS process tuning as saved, applied at start
    let initial_settings = state.service.settings();
    state.service.apply_low_latency(initial_settings.le_audio_low_latency);
    crate::processes::apply_process_tuning(&state);
    {
        let p = proxy.clone();
        state.set_restart_handler(Box::new(move || {
            let _ = p.send_event(UserEvent::Restart);
        }));
    }
    {
        let state = state.clone();
        std::thread::Builder::new()
            .name("audio-endpoints".into())
            .spawn(move || watch_audio_endpoints(&state))
            .expect("spawning the audio endpoint thread");
    }
    {
        let state = state.clone();
        std::thread::Builder::new()
            .name("wireless-watch".into())
            .spawn(move || watch_wireless_environment(&state))
            .expect("spawning the wireless watch thread");
    }
    {
        let state = state.clone();
        std::thread::Builder::new()
            .name("automation-watch".into())
            .spawn(move || crate::state::watch_automation(&state))
            .expect("spawning the automation watch thread");
    }
    {
        let state = state.clone();
        std::thread::Builder::new()
            .name("service-events".into())
            .spawn(move || {
                while let Ok(e) = rx.recv() {
                    state.on_service_event(e);
                }
            })
            .expect("spawning the service event thread");
    }
    state.watch_idle_listen();
    state.watch_le_returning();
    // The session that ran when the PC shut down (issue #829)
    state.resume_last_session();
    let restart_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let ipc_stop = Arc::new(tokio::sync::Notify::new());
    let ipc_thread = {
        let state = state.clone();
        let quit = proxy.clone();
        let ipc_stop_rx = Arc::clone(&ipc_stop);
        std::thread::Builder::new()
            .name("ipc".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build() {
                    Ok(rt) => rt,
                    Err(e) => {
                        tracing::error!("IPC runtime: {e}");
                        return;
                    }
                };
                rt.block_on(async move {
                    tokio::spawn(sampler(state.clone()));
                    if watches_v1 {
                        tokio::spawn(watch_v1(state.clone()));
                    }
                    if !holds_old_core_mutex {
                        tokio::spawn(hold_old_core_mutex());
                    }
                    let (name, old_name) = match win_sys::pipe::current_user_sid() {
                        Ok(sid) => (ipc::pipe_name(&sid), ipc::old_pipe_name(&sid)),
                        Err(e) => {
                            tracing::error!("cannot read the user SID: {e}");
                            return;
                        }
                    };
                    tokio::select! {
                        r = crate::server::serve(state, name, old_name) => {
                            if let Err(e) = r {
                                tracing::error!("IPC server: {e}");
                                let _ = quit.send_event(UserEvent::Quit);
                            }
                        }
                        _ = ipc_stop_rx.notified() => {
                            tracing::debug!("IPC server stopping for exit/restart");
                        }
                    }
                });
                rt.shutdown_timeout(Duration::from_millis(200));
            })
            .expect("spawning the IPC thread")
    };
    {
        let p = proxy.clone();
        MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
            let _ = p.send_event(UserEvent::Menu(e.id.0));
        }));
        let p = proxy.clone();
        TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                let _ = p.send_event(UserEvent::Click);
            }
        }));
    }
    state.check_update_if_due();
    if !background {
        launch_ui(None);
    }

    let mut tray: Option<TrayIcon> = None;
    // Balloons from the tray icon; on this thread (not Send)
    let mut notifier: Option<TrayNotifier> = None;
    let mut view: Option<TrayView> = None;
    let mut image = crate::tray_image::TrayImage::new();
    let mut exiting = false;
    let restart_loop = Arc::clone(&restart_flag);
    let ipc_stop_loop = Arc::clone(&ipc_stop);
    let exit_code = event_loop.run_return(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            TaoEvent::NewEvents(StartCause::Init) => {
                let v = view.clone().unwrap_or(TrayView {
                    streaming: false,
                    tooltip: "KikuLink".into(),
                    profiles: Vec::new(),
                    labels: Vec::new(),
                    active_profile: None,
                    language: "en".into(),
                    noise_modes: Vec::new(),
                    noise: None,
                    battery: None,
                });
                let size = image.size();
                let icon = crate::tray_image::app_icon(size);
                tracing::info!("tray icon: {size} px");
                let mut b = TrayIconBuilder::new()
                    .with_menu(Box::new(build_menu(&v)))
                    .with_menu_on_left_click(false)
                    .with_tooltip(&v.tooltip);
                if let Some(i) = icon {
                    b = b.with_icon(i);
                }
                // Classic surround's rear core plays unseen: the tray
                // icon is the main core's
                if crate::classic::is_rear_core() {
                    tracing::info!("tray icon: none (classic surround's rear core)");
                } else {
                    match b.build() {
                        Ok(t) => {
                            notifier = Some(TrayNotifier::new(t.window_handle() as isize));
                            image.show(&t, v.battery);
                            tray = Some(t);
                        }
                        Err(e) => tracing::error!("tray icon: {e}"),
                    }
                }
                let p = proxy.clone();
                win_sys::quick_settings::watch_opened(move || {
                    let _ = p.send_event(UserEvent::QuickSettingsOpened);
                });
            }
            TaoEvent::UserEvent(UserEvent::Tray(v)) => {
                if let Some(t) = &tray {
                    t.set_menu(Some(Box::new(build_menu(&v))));
                    let _ = t.set_tooltip(Some(&v.tooltip));
                    image.show(t, v.battery);
                }
                view = Some(v);
            }
            TaoEvent::UserEvent(UserEvent::Click) => {
                win_sys::notify::allow_foreground_for_click();
                launch_ui(state.tray_click_opens_flyout().then_some("--flyout"));
            }
            TaoEvent::UserEvent(UserEvent::QuickSettingsOpened) => {
                if state.flyout_with_quick_settings() {
                    launch_ui(Some("--quick-settings"));
                }
            }
            TaoEvent::UserEvent(UserEvent::Balloon(b)) => match &notifier {
                Some(n) => show_balloon(n, b),
                None => tracing::info!("no tray icon for the balloon \"{}\"", b.title),
            },
            TaoEvent::UserEvent(UserEvent::Menu(id)) => match id.as_str() {
                "open" => launch_ui(None),
                "disconnect" => state.stop(),
                "exit" => {
                    if !exiting {
                        exiting = true;
                        let s = state.clone();
                        if std::thread::Builder::new()
                            .name("tray-exit".into())
                            .spawn(move || {
                                s.auto_restore_on_exit();
                                s.quit();
                            })
                            .is_err()
                        {
                            state.auto_restore_on_exit();
                            state.quit();
                        }
                    }
                }
                other => {
                    if let Some(mode) = view.as_ref().and_then(|v| noise_mode_of(v, other)) {
                        if !state.service.set_noise_control(mode) {
                            tracing::info!("tray: the earbuds take no {mode:?} now");
                        }
                    } else if let Some(i) = other.strip_prefix("profile:").and_then(|i| i.parse::<usize>().ok()) {
                        let name = view.as_ref().and_then(|v| v.profiles.get(i).cloned());
                        if let Some(name) = name
                            && let Err(e) = state.start_profile(&name)
                        {
                            tracing::warn!("tray: cannot start {name}: {}", e.code);
                        }
                    }
                }
            },
            TaoEvent::UserEvent(UserEvent::Restart) => {
                tracing::info!("restarting core process");
                notifier = None;
                tray = None;
                service.shutdown();
                restart_loop.store(true, std::sync::atomic::Ordering::Release);
                ipc_stop_loop.notify_waiters();
                *control_flow = ControlFlow::Exit;
            }
            TaoEvent::UserEvent(UserEvent::Quit) => {
                tracing::info!("exiting");
                notifier = None;
                tray = None;
                // Streaming stops and the adapter is released before exit
                service.shutdown();
                ipc_stop_loop.notify_waiters();
                // Settings > Restore: the files change now that
                // nothing holds them, then the core starts again
                if let Some(change) = crate::settings_backup::take() {
                    crate::settings_backup::apply(&kikulink_core::paths::config_dir(), &change);
                    crate::settings_backup::start_again();
                }
                *control_flow = ControlFlow::Exit;
            }
            _ => {}
        }
    });
    let _ = ipc_thread.join();
    drop(instance);
    drop(old_core_guard);
    drop(v1_guard);
    if restart_flag.load(std::sync::atomic::Ordering::Acquire)
        && let Ok(exe) = std::env::current_exe()
    {
        let pid_str = std::process::id().to_string();
        let mut cmd = std::process::Command::new(exe);
        cmd.args(["--background", "--after-restart", &pid_str])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
        if let Err(e) = cmd.spawn() {
            tracing::warn!("relaunching core after restart failed: {e}");
        }
    }
    exit_code
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_installed_service_keeps_the_per_user_core_from_starting() {
        use ipc::service_state::ServiceState;
        let installed =
            |running, trusted_path| ServiceState::Installed { version: "3.0.3".into(), running, trusted_path };
        assert!(!service_hosts_core(&ServiceState::NotInstalled, false));
        assert!(service_hosts_core(&installed(true, true), false));
        // Stopped, or registered with another program: still never two
        // cores on one adapter
        assert!(service_hosts_core(&installed(false, true), false));
        assert!(service_hosts_core(&installed(true, false), false));
        // A test instance has its own adapter and pipes
        assert!(!service_hosts_core(&installed(true, true), true));
    }

    #[test]
    fn link_samples_from_the_counters() {
        let stats = bt_host::LinkStats::default();
        let r = Ordering::Relaxed;
        let t0 = Instant::now();
        let (first, total) = link_sample(0, &stats, None, t0, 48000, None, false, None);
        assert_eq!(first.packets_per_second, 0.0);
        assert!(first.acl_packet.is_none());
        assert_eq!(first.queue_capacity, Some(64));
        assert_eq!((first.controller_backlog, first.controller_backlog_ms), (Some(0), None));
        assert!(first.remote_chip.is_none() && first.link_details.is_none());
        assert_eq!(first.sink_delay_ms, None);
        assert_eq!(first.encode, None);
        // One second later: 120 packets of 1005 bytes, 2 dropped, after a
        // stream that started at 10 packets; the device reported its delay
        stats.set_sink_delay(Some(1875));
        stats.start_packets.store(10, r);
        stats.stream_starts.store(1, r);
        stats.packets_sent.store(120, r);
        stats.bytes_sent.store(120 * 1005, r);
        stats.queue_drops.store(2, r);
        // 240 ACL packets (two per media packet), the controller held 12 at most
        stats.acl_packets_sent.store(240, r);
        stats.controller_backlog_peak.record(12);
        // Two Windows capture gaps, one of them 10 ms long, before the
        // stream started and three more since
        stats.start_capture_discontinuities.store(2, r);
        stats.start_capture_lost.store(480, r);
        stats.capture_discontinuities.store(5, r);
        stats.capture_lost_frames.store(480 + 960, r);
        // 375 SBC frames (1 s at 48 kHz) took 15 ms, the longest 120 us
        stats.encode.add(375, 15_000_000, 1_000_000_000, 120_000);
        let (s, _) = link_sample(1000, &stats, Some(total), t0 + Duration::from_secs(1), 48000, None, false, None);
        assert!((s.packets_per_second - 120.0).abs() < 1e-6);
        assert_eq!(s.acl_packet, Some(AclPacket { name: "3-DH5".into(), slots: 6, from_features: Some(false) }));
        assert_eq!(s.controller_backlog, Some(12));
        assert!((s.controller_backlog_ms.unwrap() - 50.0).abs() < 1e-6);
        assert!((s.avg_packet_bytes.unwrap() - 1005.0).abs() < 1e-6);
        assert!((s.airtime - 120.0 * 6.0 * 625e-6).abs() < 1e-9);
        assert_eq!(s.dropped, 2);
        let c = s.counters.unwrap();
        assert_eq!((c.total.packets, c.stream_start.packets, c.stream_starts), (120, 10, 1));
        assert_eq!(s.source_rate, Some(48000));
        assert_eq!(s.sink_delay_ms, Some(187.5));
        assert_eq!(s.encode.as_deref(), Some(&EncodeLoad { load: 0.015, avg_us: 40.0, max_us: 120.0 }));
        assert!(s.iso.is_none());
        assert_eq!((s.capture_discontinuities, s.capture_lost), (Some(3), Some(960)));
        assert_eq!((c.total.capture_discontinuities, c.total.capture_lost), (5, 1440));
    }

    #[test]
    fn sink_samples_from_the_reception() {
        let t0 = Instant::now();
        let mut r = kikulink_core::sink::Reception {
            packets: 1000,
            bytes: 1000 * 500,
            radio: bt_host::sink::SinkRadio {
                rssi: Some(-3),
                afh_in_use: Some(40),
                afh_map: Some([0xFF; 10]),
                features: None,
            },
            same_adapter: true,
            report: ipc::SinkState {
                packets: 990,
                lost: 2,
                late: 1,
                buffer_ms: Some(140),
                drift_ppm: Some(-35),
                ..Default::default()
            },
        };
        let (first, c) = sink_sample(&r, None, t0);
        assert_eq!((first.packets_per_second, first.airtime), (0.0, None));
        assert_eq!((first.lost, first.late, first.buffer_ms, first.drift_ppm), (2, 1, Some(140), Some(-35)));
        assert_eq!((first.rssi, first.afh_in_use, first.same_adapter), (Some(-3), Some(40), true));
        // A second later: 90 packets of 500 bytes, one 3-DH3 each and
        // the reply slot (features not known: EDR 3 Mbps)
        r.packets += 90;
        r.bytes += 90 * 500;
        let (s, _) = sink_sample(&r, Some(c), t0 + Duration::from_secs(1));
        assert!((s.packets_per_second - 90.0).abs() < 1e-6 && (s.bytes_per_second - 45000.0).abs() < 1e-6);
        assert_eq!(s.acl_packet, Some(AclPacket { name: "3-DH3".into(), slots: 4, from_features: Some(false) }));
        assert!((s.airtime.unwrap() - 90.0 * 4.0 * 625e-6).abs() < 1e-9);
        // A source with EDR 2 Mbps only (5-slot packets): 2-DH5, as its
        // features allow
        r.radio.features = Some(bt_host::stats::RemoteFeatures([0x03, 0, 0, 0x02, 0, 0x01, 0, 0]));
        let (s, _) = sink_sample(&r, Some(c), t0 + Duration::from_secs(1));
        assert_eq!(s.acl_packet, Some(AclPacket { name: "2-DH5".into(), slots: 6, from_features: Some(true) }));
    }

    #[test]
    fn le_audio_samples_carry_the_iso_counters() {
        let stats = bt_host::LinkStats::default();
        let r = Ordering::Relaxed;
        let t0 = Instant::now();
        let le = bt_host::LeStreamStats {
            sets_encoded: 990,
            sets_sent: 1000,
            sdus_sent: 2000,
            bytes_sent: 310000,
            silence_sets: 12,
            underruns: 1,
            overflows: 3,
            send_errors: 1,
            prefill: 6,
            transport_latency_us: 4200,
            ..Default::default()
        };
        let earlier = bt_host::LeStreamStats { sdus_sent: 1800, bytes_sent: 279000, ..le };
        let (_, total) = link_sample(0, &stats, None, t0, 48000, Some((2, earlier)), false, None);
        stats.packets_sent.store(120, r);
        stats.bytes_sent.store(120 * 1005, r);
        stats.queue_depth.store(5, r);
        let (s, _) =
            link_sample(1000, &stats, Some(total), t0 + Duration::from_secs(1), 48000, Some((2, le)), false, None);
        assert_eq!(
            s.iso,
            Some(IsoCounters {
                cis: 2,
                sdu_sets: 1000,
                silence: 12,
                underruns: 1,
                dropped: 3,
                prefill: 6,
                transport_latency_us: Some(4200),
            })
        );
        // The rates are the SDUs' (not the A2DP counters'), drops its own
        assert_eq!((s.bytes_per_second, s.packets_per_second), (31000.0, 200.0));
        assert_eq!(s.dropped, 4);
        // No A2DP media figures while LE Audio streams
        assert_eq!((s.airtime, s.queue_depth), (0.0, 0));
        assert!(s.acl_packet.is_none() && s.queue_capacity.is_none());
        assert!(s.controller_backlog.is_none());
        assert_eq!(s.source_rate, Some(48000));
    }

    #[test]
    fn mic_samples_cover_hfp_and_le_audio() {
        let stats = bt_host::LinkStats::default();
        let r = Ordering::Relaxed;
        stats.voice_rx_packets.store(200, r);
        stats.voice_rx_bad.store(4, r);
        stats.voice_rx_decoded.store(196, r);
        stats.voice_rx_concealed.store(3, r);
        stats.voice_rx_overflow.store(12, r);
        let hfp = MicProbe {
            status: ipc::VoiceStatus { codec: "msbc".into(), link: "hfp".into(), rate: 16_000, ..Default::default() },
            le_rx: None,
            level: Some(pipeline::mic_monitor::MicLevelWindow {
                peak_db: -6.0,
                rms_db: -18.5,
                clipped: 1,
                samples: 4000,
            }),
            render: Some(kikulink_core::RenderStats {
                frames_written: 16_000,
                silence_frames: 640,
                underruns: 1,
                overflow: 2,
                dropped: 5,
                duplicated: 0,
                queued: 640,
                ratio_ppm: 0,
            }),
        };
        let t0 = Instant::now();
        let (s_hfp, _) = link_sample(1000, &stats, None, t0, 16_000, None, true, Some(&hfp));
        let m_hfp = s_hfp.mic.as_ref().expect("hfp mic sample");
        assert_eq!(m_hfp.link, "hfp");
        assert_eq!(m_hfp.codec, "msbc");
        assert_eq!(
            (m_hfp.packets, m_hfp.bad_packets, m_hfp.decoded_frames, m_hfp.concealed_frames, m_hfp.rx_overflow),
            (200, 4, 196, 3, 12)
        );
        assert_eq!((m_hfp.late_sdus, m_hfp.jitter_resyncs, m_hfp.decode_errors), (None, None, None));
        assert_eq!((m_hfp.peak_db, m_hfp.rms_db, m_hfp.clipped_samples), (Some(-6.0), Some(-18.5), 1));
        assert_eq!(m_hfp.render_queued_ms, Some(40.0));
        assert_eq!(m_hfp.render.unwrap().underruns, 1);
        assert_eq!(s_hfp.voice_rx, Some(VoiceRxCounters { packets: 200, bad: 4, concealed: 3 }));

        let le_probe = MicProbe {
            status: ipc::VoiceStatus { codec: "lc3".into(), link: "le".into(), rate: 32_000, ..Default::default() },
            le_rx: Some(pipeline::le_rx::MicCounters {
                sdus: 100,
                decoded: 96,
                concealed: 8,
                late: 2,
                resyncs: 1,
                frames_out: 96,
                errors: 1,
            }),
            level: None,
            render: None,
        };
        let (s_le, _) = link_sample(1250, &stats, None, t0, 48_000, None, false, Some(&le_probe));
        assert!(s_le.voice.is_none());
        let m_le = s_le.mic.as_ref().expect("le mic sample");
        assert_eq!(m_le.link, "le");
        assert_eq!((m_le.packets, m_le.bad_packets, m_le.decoded_frames, m_le.concealed_frames), (100, 3, 96, 8));
        assert_eq!((m_le.late_sdus, m_le.jitter_resyncs, m_le.decode_errors), (Some(2), Some(1), Some(1)));
        assert_eq!(s_le.voice_rx, Some(VoiceRxCounters { packets: 104, bad: 3, concealed: 8 }));
    }
}
