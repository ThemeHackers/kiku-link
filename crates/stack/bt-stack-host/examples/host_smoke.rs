//! Plays a test tone as SBC to emulated headphones (bluecaster-emu-headset), through
//! `Arc<dyn Host>` alone and in the order the core makes its calls
//! (stream.rs), and writes the HCI capture bluecaster_decode checks:
//!
//! `cargo run -p bt-stack-host --example host_smoke -- 127.0.0.1:PORT
//! 00:A2:D0:00:00:02 OUT.pklg [SECONDS] [ROUNDS] [busy]`
//!
//! With `busy`, the streams start as those that take most of the radio time.
//!
//! `bluecaster-emu-test "stack/*"` runs it against many headphones. Exits with
//! an error when a step fails, a packet was dropped or the connection was
//! lost.

use std::error::Error;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use a2dp_caps::sbc::{Allocation, ChannelMode, SbcConfig};
use bt_api::{A2dpSetup, BusyStart, EndpointDef, Host, NoObserver, RemoteSeps, SetConfiguration, parse_addr};
use bt_hci::capture::{HciCapture, Keep};
use bt_stack_host::{HostConfig, StackHost};
use codec_sbc::SbcFrameEncoder;
use hci_transport::{Transport, TransportConfig};
use media_queue::{LinkStats, MediaPacket, MediaSink};
use test_signal::{Signal, SignalGen};

const RATE: u32 = 44_100;
/// 44.1 kHz, joint stereo, 16 blocks, 8 subbands, loudness, bitpool 2 to 53
const SBC: [u8; 4] = [0x21, 0x15, 2, 53];
/// Everything a source may offer
const SBC_ALL: [u8; 4] = [0xFF, 0xFF, 2, 53];
/// SBC frames in a packet: the count has four bits
const MAX_FRAMES: usize = 15;
const TAG: u16 = 0;

fn main() -> Result<(), Box<dyn Error>> {
    tracing_subscriber::fmt().init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [port, sink, capture_path, rest @ ..] = &args[..] else {
        return Err("usage: host_smoke HOST:PORT ADDRESS OUT.pklg [SECONDS] [ROUNDS] [busy]".into());
    };
    let addr = parse_addr(sink).ok_or("not a Bluetooth address")?;
    let seconds: f64 = rest.first().map_or(Ok(5.0), |s| s.parse())?;
    let rounds: u32 = rest.get(1).map_or(Ok(1), |s| s.parse())?;
    let busy = match rest.get(2).map(String::as_str) {
        None => None,
        Some("busy") => Some(BusyStart { afh_wait: Duration::from_secs(1), leave_bad_channels: false }),
        Some(other) => return Err(format!("{other}: not an option").into()),
    };

    let capture = HciCapture::new();
    capture.set_keep(Keep { audio: true, private: false });
    capture.start(Path::new(capture_path))?;
    let sbc = EndpointDef { tag: TAG, label: "SBC", codec_type: 0, caps: SBC_ALL.to_vec(), config: SBC.to_vec() };
    let a2dp = A2dpSetup { source: vec![sbc], sink: Vec::new(), observer: Arc::new(NoObserver) };
    let config =
        HostConfig { local_name: "BlueCaster smoke test".into(), capture: capture.clone(), ..HostConfig::new(a2dp) };
    let transport = Transport { config: TransportConfig::Tcp(port.clone()), on_shared_radio: None, devices: None };
    let host: Arc<dyn Host> = Arc::new(
        StackHost::start(config, Box::new(transport), Arc::<LinkStats>::default())
            .map_err(|e| format!("the stack did not start: {e:?}"))?,
    );
    let events = host.take_events().ok_or("no events")?;
    host.set_afh_policy("auto");
    host.set_busy_start(busy);

    for _ in 0..rounds {
        host.set_media_payload_limit(1005);
        host.set_media_keys(true);
        host.set_restore_volume(None);
        let seps = host
            .connect_retrying(addr, &|| false, &mut |attempt, of| println!("retry {attempt} of {of}"))
            .map_err(|f| format!("not connected: {f:?}"))?;
        println!("{} endpoints", seps.audio_sinks);
        let config = choose(&seps).ok_or("no SBC endpoint")?;
        let payload = host.configure(&config).map_err(|e| format!("not configured: {e:?}"))?;
        if !host.start_stream() {
            return Err("not started".into());
        }
        let mut media = host.take_media_sink().ok_or("no media sink")?;
        let played = play(&mut media, payload.into(), seconds);
        host.return_media_sink(media);
        let lost = host.check_disconnected() || !host.is_streaming();
        host.stop_stream();
        host.disconnect();
        host.drop_acl_link(Duration::from_secs(5));
        let (packets, frames) = played?;
        if lost {
            return Err("the connection was lost".into());
        }
        println!("sent {packets} packets, {frames} frames");
    }
    host.shutdown();
    capture.stop();
    for e in events.try_iter() {
        println!("event {e:?}");
    }
    let dropped = host.stats().dropped();
    let sent = host.stats().packets_sent.load(Ordering::Relaxed);
    if dropped > 0 { Err(format!("{dropped} packets dropped, {sent} sent").into()) } else { Ok(()) }
}

fn choose(seps: &RemoteSeps) -> Option<SetConfiguration> {
    let sep = seps.seps.iter().find(|s| s.codec_type == 0)?;
    Some(SetConfiguration { tag: TAG, label: "SBC", remote_seid: sep.seid, codec_type: 0, info: SBC.to_vec() })
}

/// Encodes and queues the tone in real time
fn play(media: &mut MediaSink, payload: usize, seconds: f64) -> Result<(u32, u32), Box<dyn Error>> {
    let mut encoder = SbcFrameEncoder::new(SbcConfig {
        sample_rate: RATE,
        channel_mode: ChannelMode::JointStereo,
        blocks: 16,
        subbands: 8,
        allocation: Allocation::Loudness,
        bitpool: 53,
    })?;
    let samples = encoder.pcm_samples();
    let per_packet = ((payload - 1) / encoder.max_frame_len()).min(MAX_FRAMES);
    let mut tone = SignalGen::new(Signal::default(), RATE);
    let mut pcm = vec![0i16; samples];
    let (start, mut packets, mut frames) = (Instant::now(), 0u32, 0u32);
    let frame_samples = (samples / 2) as u32;
    while f64::from(frames * frame_samples) < seconds * f64::from(RATE) {
        let mut packet = MediaPacket { timestamp: frames * frame_samples, ..MediaPacket::default() };
        packet.data[0] = per_packet as u8;
        let mut len = 1;
        for _ in 0..per_packet {
            for sample in pcm.as_chunks_mut::<2>().0 {
                let [l, r] = tone.next_frame();
                sample[0] = (l * 32767.0) as i16;
                sample[1] = (r * 32767.0) as i16;
            }
            len += encoder.encode(&pcm, &mut packet.data[len..])?;
            frames += 1;
        }
        packet.len = len as u16;
        // When its audio would have been captured
        let due = Duration::from_secs_f64(f64::from(frames * frame_samples) / f64::from(RATE));
        std::thread::sleep(due.saturating_sub(start.elapsed()));
        if !media.send(&packet) {
            return Err("the stream stopped".into());
        }
        packets += 1;
    }
    Ok((packets, frames))
}
