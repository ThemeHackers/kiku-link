//! Measures how long captured audio waits before the capture thread reads it,
//! with the engine at its default period and at the smallest period the
//! device takes in shared mode (IAudioClient3).
//!
//!     cargo run -p audio-capture --example latency_probe [-- <seconds> [<output name part> [<input name part>]]]
//!
//! What it does to the PC: it plays silence on the default output (so the
//! engine runs even when nothing else plays) and, in the second part, asks
//! for that output's minimum engine period. Both end with the probe. It
//! never changes a device setting. A recording device is opened only when
//! its name is given: then it records from it for a while through the
//! capture code, once as usual and once at the shortest period
//! (CaptureOptions::low_latency), and discards what it records.
//!
//! Per packet it records the frames, the gap since the previous packet and
//! the packet's age when read: the QPC time of the read (IAudioClock) minus
//! the QPC time of the packet's first frame (IAudioCaptureClient).
//!
//! Loopback itself cannot be opened at a shorter period: Windows refuses
//! IAudioClient3::InitializeSharedAudioStream with the loopback flag
//! (0x88890021, measured 2026-12-22), so the probe does not try it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use wasapi::{DeviceEnumerator, Direction, SampleType, StreamMode, TimingMode, WaveFormat};

/// What the capture code asks for (loopback.rs BUFFER_HNS)
const APP_BUFFER_HNS: i64 = 100_000;

pub fn main() {
    let secs: u64 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(3);
    let _ = wasapi::initialize_mta();
    let enumerator = DeviceEnumerator::new().expect("device enumerator");

    println!("Engine periods (frames, from IAudioClient3::GetSharedModeEnginePeriod):");
    for dir in [Direction::Render, Direction::Capture] {
        let Ok(list) = enumerator.get_device_collection(&dir) else { continue };
        for d in &list {
            let Ok(d) = d else { continue };
            let name = d.get_friendlyname().unwrap_or_default();
            let Ok(client) = d.get_iaudioclient() else { continue };
            let Ok(mix) = client.get_mixformat() else { continue };
            let rate = mix.get_samplespersec();
            let ms = |f: u32| f64::from(f) * 1000.0 / f64::from(rate.max(1));
            let dev = client.get_device_period();
            match client.get_shared_mode_engine_period(&mix) {
                Ok(p) => println!(
                    "  {:<7} {name}: {rate} Hz, default {} ({:.2} ms), min {} ({:.2} ms), fundamental {}, max {}; \
                     GetDevicePeriod {dev:?}",
                    format!("{dir:?}"),
                    p.default,
                    ms(p.default),
                    p.min,
                    ms(p.min),
                    p.fundamental,
                    p.max
                ),
                Err(e) => println!("  {dir:?} {name}: {rate} Hz, GetSharedModeEnginePeriod failed: {e}"),
            }
        }
    }

    let device = match std::env::args().nth(2) {
        Some(part) => enumerator
            .get_device_collection(&Direction::Render)
            .expect("outputs")
            .into_iter()
            .flatten()
            .find(|d| d.get_friendlyname().is_ok_and(|n| n.contains(&part)))
            .expect("no output with that name"),
        None => enumerator.get_default_device(&Direction::Render).expect("default output"),
    };
    println!("\nOutput: {}", device.get_friendlyname().unwrap_or_default());
    let probe_client = device.get_iaudioclient().expect("client");
    let mix = probe_client.get_mixformat().expect("mix format");
    let rate = mix.get_samplespersec();
    let current = |label: &str| {
        if let Ok((_, now)) = probe_client.get_current_shared_mode_engine_period() {
            println!("{label}: {now} frames ({:.2} ms)", f64::from(now) * 1000.0 / f64::from(rate));
        }
    };
    current("current engine period");

    println!("\n== A: engine at its default period (silence played with a plain shared stream)");
    {
        let _player = Player::start(&device, None);
        measure(&device, APP_BUFFER_HNS, secs, rate);
        println!("-- same, loopback asking for the smallest buffer (0)");
        measure(&device, 0, secs, rate);
    }

    let min = probe_client.get_shared_mode_engine_period(&mix).map(|p| p.min).unwrap_or(0);
    println!("\n== B: engine at the minimum period ({min} frames) asked for by a silent IAudioClient3 stream");
    {
        let player = Player::start(&device, Some(min));
        current("current engine period now");
        if player.is_some() {
            measure(&device, APP_BUFFER_HNS, secs, rate);
            println!("-- same, loopback asking for the smallest buffer (0)");
            measure(&device, 0, secs, rate);
        }
    }
    current("\ncurrent engine period after the probe");

    if let Some(part) = std::env::args().nth(3) {
        let input = enumerator
            .get_device_collection(&Direction::Capture)
            .expect("inputs")
            .into_iter()
            .flatten()
            .find(|d| d.get_friendlyname().is_ok_and(|n| n.contains(&part)))
            .expect("no input with that name");
        let id = input.get_id().expect("id");
        println!("\n== D: recording from {} through the capture code", input.get_friendlyname().unwrap_or_default());
        for low_latency in [false, true] {
            record(&id, low_latency, secs);
        }
    }
}

/// Counts what a recording device delivers through [`audio_capture::Capture`]
fn record(id: &str, low_latency: bool, secs: u64) {
    use audio_capture::{Capture, CaptureOptions, Format, Sink, Source};
    use std::sync::atomic::AtomicU64;
    struct Count(Arc<(AtomicU64, AtomicU64)>);
    impl Sink for Count {
        fn audio(&mut self, _: &[u8], frames: usize, _: Format) {
            self.0.0.fetch_add(frames as u64, Ordering::Relaxed);
            self.0.1.fetch_add(1, Ordering::Relaxed);
        }
        fn silence(&mut self, _: usize, _: Format) {}
    }
    // The rate of the device itself: Windows converts nothing
    let options = CaptureOptions { low_latency, ..CaptureOptions::default() };
    let capture = match Capture::open_local(&Source::CaptureDevice { id: id.to_owned() }, &options) {
        Ok(c) => c,
        Err(e) => {
            println!("   low_latency {low_latency}: open failed: {e}");
            return;
        }
    };
    let rate = capture.format().sample_rate;
    let counts = Arc::new((AtomicU64::new(0), AtomicU64::new(0)));
    let running = capture.start(Box::new(Count(counts.clone()))).expect("start");
    thread::sleep(Duration::from_secs(secs));
    let period = running.period();
    let discontinuities = running.discontinuities();
    running.stop();
    let (frames, calls) = (counts.0.load(Ordering::Relaxed), counts.1.load(Ordering::Relaxed));
    println!(
        "   low_latency {low_latency}: period {:?}, {frames} frames in {calls} packets ({:.2} ms per packet), \
         {:.1}% of real time, {discontinuities} discontinuities",
        period,
        frames as f64 * 1000.0 / f64::from(rate) / calls.max(1) as f64,
        frames as f64 * 100.0 / (f64::from(rate) * secs as f64)
    );
}

fn report(buffer: u32, buffer_hns: i64, frames: &[f64], gaps: &[f64], ages: &[f64], rate: u32) {
    let ms = |f: f64| f * 1000.0 / f64::from(rate);
    println!(
        "   loopback buffer asked {:.1} ms, granted {buffer} frames ({:.2} ms); {} packets",
        buffer_hns as f64 / 10_000.0,
        ms(f64::from(buffer)),
        frames.len()
    );
    let (f_min, f_avg, f_max) = stats(frames);
    println!("   packet frames min {f_min:.0} avg {f_avg:.1} max {f_max:.0} ({:.2} ms avg)", ms(f_avg));
    let (g_min, g_avg, g_max) = stats(gaps);
    println!("   gap between packets ms: min {g_min:.2} avg {g_avg:.2} max {g_max:.2}");
    let (a_min, a_avg, a_max) = stats(ages);
    println!(
        "   age of a packet's first frame when read, ms: min {a_min:.2} avg {a_avg:.2} max {a_max:.2} (p99 {:.2})",
        percentile(ages, 0.99)
    );
}

/// A render stream playing silence, so that the engine runs (and, with a
/// period, runs at that period)
struct Player {
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Player {
    fn start(device: &wasapi::Device, period: Option<u32>) -> Option<Player> {
        let id = device.get_id().ok()?;
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::channel();
        let s = stop.clone();
        let thread = thread::spawn(move || {
            let _ = wasapi::initialize_mta();
            let device = DeviceEnumerator::new().unwrap().get_device(&id).unwrap();
            let mut client = device.get_iaudioclient().unwrap();
            let mix = client.get_mixformat().unwrap();
            let r = match period {
                Some(p) => client.initialize_shared_audio_stream(&mix, TimingMode::Events, p),
                None => client.initialize_client(
                    &mix,
                    &Direction::Render,
                    &StreamMode::EventsShared { autoconvert: false, buffer_duration_hns: 0 },
                ),
            };
            if let Err(e) = r {
                println!("   player: Initialize failed: {e}");
                let _ = tx.send(false);
                return;
            }
            let event = client.set_get_eventhandle().unwrap();
            let render = client.get_audiorenderclient().unwrap();
            let size = client.get_buffer_size().unwrap();
            println!("   player: buffer {size} frames");
            let frame = mix.get_blockalign() as usize;
            let zeros = vec![0u8; size as usize * frame];
            client.start_stream().unwrap();
            let _ = tx.send(true);
            while !s.load(Ordering::Relaxed) {
                let _ = event.wait_for_event(100);
                let n = client.get_available_space_in_frames().unwrap_or(0) as usize;
                let _ = render.write_to_device(n, &zeros[..n * frame], None);
            }
            let _ = client.stop_stream();
        });
        if rx.recv().unwrap_or(false) {
            Some(Player { stop, thread: Some(thread) })
        } else {
            let _ = thread.join();
            None
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Loopback of `device` as the capture code opens it, for `secs`
fn measure(device: &wasapi::Device, buffer_hns: i64, secs: u64, rate: u32) {
    let mut client = device.get_iaudioclient().expect("client");
    let wave = WaveFormat::new(32, 32, &SampleType::Float, rate as usize, 2, None);
    let mode = StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: buffer_hns };
    if let Err(e) = client.initialize_client(&wave, &Direction::Capture, &mode) {
        println!("   loopback Initialize failed: {e}");
        return;
    }
    let event = client.set_get_eventhandle().expect("event");
    let capture = client.get_audiocaptureclient().expect("capture client");
    let clock = client.get_audioclock().expect("clock");
    let buffer = client.get_buffer_size().unwrap_or(0);
    let _mmcss = win_sys::mmcss::MmcssGuard::register(win_sys::mmcss::MmcssTask::Audio).ok();
    client.start_stream().expect("start");
    let mut buf = vec![0u8; rate as usize * 8];
    let mut frames = Vec::new();
    let mut gaps = Vec::new();
    let mut ages = Vec::new();
    let mut last: Option<Instant> = None;
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(secs) {
        let _ = event.wait_for_event(100);
        loop {
            let n = capture.get_next_packet_size().ok().flatten().unwrap_or(0) as usize;
            if n == 0 {
                break;
            }
            let Ok((n, info)) = capture.read_from_device(&mut buf[..n * 8]) else { break };
            let now_qpc = clock.get_position().map(|(_, q)| q).unwrap_or(0);
            let now = Instant::now();
            // The first half second: the stream settles
            if start.elapsed() < Duration::from_millis(500) {
                last = Some(now);
                continue;
            }
            frames.push(f64::from(n));
            if let Some(l) = last.replace(now) {
                gaps.push((now - l).as_secs_f64() * 1000.0);
            }
            if !info.flags.timestamp_error && now_qpc >= info.timestamp {
                ages.push((now_qpc - info.timestamp) as f64 / 10_000.0);
            }
        }
    }
    let _ = client.stop_stream();
    report(buffer, buffer_hns, &frames, &gaps, &ages, rate);
}

fn stats(v: &[f64]) -> (f64, f64, f64) {
    if v.is_empty() {
        return (0.0, 0.0, 0.0);
    }
    let min = v.iter().copied().fold(f64::MAX, f64::min);
    let max = v.iter().copied().fold(f64::MIN, f64::max);
    (min, v.iter().sum::<f64>() / v.len() as f64, max)
}

fn percentile(v: &[f64], p: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    s[((s.len() - 1) as f64 * p) as usize]
}
