//! The link samples the clients get while they subscribe (diag.subscribe
//! link), and the state that is read every second or two whether they do or
//! not: [`sampler`].

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use ipc::{
    AclPacket, EncodeLoad, Event, IsoCounters, LinkCounters, LinkSample, LinkTotals, MicRenderCounters, MicSample,
    SinkSample, VoiceRxCounters,
};

use crate::state::{CoreState, link_details, remote_chip};

/// The sampler's tick: link samples 4 times a second while a UI subscribes
const SAMPLE: Duration = Duration::from_millis(250);
/// A pause of the sampler this long was the PC asleep
const SLEPT: Duration = Duration::from_secs(5);
/// The rear core's link samples kept for classic.link (as many as the
/// link quality looks back)
const RECENT_LINK: usize = 40;
/// Ticks between the flow's audio rates and receiver test updates (1 s)
const RATE_TICKS: u64 = 4;
/// Ticks between capture size updates (2 s)
const CAPTURE_TICKS: u64 = 8;

/// The ISO counters of an LE Audio (experimental) stream on `cis` CIS
fn iso_counters(cis: u32, s: &bt_api::LeStreamStats) -> IsoCounters {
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
    encode: media_queue::EncodeTotals,
    /// An LE Audio stream's bytes and SDUs sent
    le_sent: Option<(u64, u64)>,
}

/// An LE Audio stream on `cis` CIS and its sender's counters
type LeSending = (u32, bt_api::LeStreamStats);

/// The encoder's time between two samples; None when nothing was encoded
fn encode_load(
    prev: &media_queue::EncodeTotals,
    now: &media_queue::EncodeTotals,
    peak_ns: u64,
) -> Option<Box<EncodeLoad>> {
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
    fn now(stats: &media_queue::LinkStats, le: Option<&LeSending>, at: Instant) -> SampleCounters {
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
    stats: &media_queue::LinkStats,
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
    stats: &media_queue::LinkStats,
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
        airtime: air.map_or(0.0, |a| a.airtime),
        avg_packet_bytes: air.map(|a| a.avg_packet_bytes),
        acl_packet: air.map(|a| AclPacket {
            name: a.packet.into(),
            slots: a.slots,
            from_features: Some(a.from_features),
        }),
        bandwidth_share: air.map(|a| a.bandwidth_share),
        queue_capacity: (iso.is_none() && !voice).then_some(media_queue::stats::MEDIA_QUEUE_PACKETS as u32),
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
        driver: None,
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
                total.dropped = s.overflows + s.send_errors;
            }
            // Far more than the second between two of these: the PC slept
            let slept = last_rates.is_some_and(|(t, _)| now.duration_since(t) > SLEPT);
            state.record_playing(total.packets, total.dropped, slept);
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
            last_link = None;
            last_sink = None;
            continue;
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
        sample.driver = kikulink_core::driver_facts::current().map(Box::new);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_samples_from_the_counters() {
        let stats = media_queue::LinkStats::default();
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
            radio: bt_api::SinkRadio {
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
        r.radio.features = Some(media_queue::stats::RemoteFeatures([0x03, 0, 0, 0x02, 0, 0x01, 0, 0]));
        let (s, _) = sink_sample(&r, Some(c), t0 + Duration::from_secs(1));
        assert_eq!(s.acl_packet, Some(AclPacket { name: "2-DH5".into(), slots: 6, from_features: Some(true) }));
    }

    #[test]
    fn le_audio_samples_carry_the_iso_counters() {
        let stats = media_queue::LinkStats::default();
        let r = Ordering::Relaxed;
        let t0 = Instant::now();
        let le = bt_api::LeStreamStats {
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
        let earlier = bt_api::LeStreamStats { sdus_sent: 1800, bytes_sent: 279000, ..le };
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
        let stats = media_queue::LinkStats::default();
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
