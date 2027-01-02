//! Tests BlueCaster's side of its own virtual cable with the driver loaded
//! (docs/virtual-audio-driver-dev.md). As an administrator, in the test VM:
//!
//!     cable_microphone microphone <seconds> [<ppm>]
//!     cable_microphone speaker <seconds> [<ppm>]
//!
//! `microphone`: a tone at 16 kHz goes into the cable as the headset's
//! microphone does, from a clock that is `ppm` faster than the PC's.
//! `audio-check tone`, started right after it, records the cable and checks
//! the tone.
//!
//! `speaker`: reads what is played to the cable (`audio-check loop`), and
//! runs it `ppm` faster.

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let number = |n: usize| args.get(n).and_then(|a| a.parse::<i32>().ok());
    let seconds = number(1).unwrap_or(10).unsigned_abs().max(3);
    let ppm = number(2).unwrap_or(0);
    let passed = match args.first().map(String::as_str) {
        Some("microphone") => on_windows::microphone(seconds, ppm),
        Some("speaker") => on_windows::speaker(seconds, ppm),
        _ => Err("cable_microphone microphone|speaker <seconds> [<ppm>]".into()),
    };
    match passed {
        Ok(()) => println!("PASS"),
        Err(e) => {
            println!("FAIL: {e}");
            return std::process::ExitCode::FAILURE;
        }
    }
    std::process::ExitCode::SUCCESS
}

#[cfg(not(windows))]
fn main() {
    println!("Only Windows has BlueCaster's own cable");
}

#[cfg(windows)]
mod on_windows {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::thread::sleep;
    use std::time::{Duration, Instant};

    use audio_capture::{Capture, CaptureOptions, Format, Sink, Source};
    use audio_render::Renderer;

    const RATE: u32 = 16_000;
    const HZ: f64 = 440.0;
    const LOUD: f64 = 8_000.0;

    /// Counts the samples that are not silent
    #[derive(Clone, Default)]
    struct Loud(Arc<AtomicU64>);

    impl Sink for Loud {
        fn audio(&mut self, data: &[u8], _: usize, format: Format) {
            let samples = data.chunks_exact(format.sample_format.bytes_per_sample());
            let loud = samples.filter(|s| s.iter().any(|&b| b != 0)).count();
            self.0.fetch_add(loud as u64, Ordering::Relaxed);
        }

        fn silence(&mut self, _: usize, _: Format) {}
    }

    pub fn microphone(seconds: u32, ppm: i32) -> Result<(), String> {
        let devices = audio_capture::render_devices().map_err(|e| e.to_string())?;
        let cable = devices
            .iter()
            .find(|d| audio_capture::own_cable_of_output(&d.id).is_some())
            .ok_or("no cable of BlueCaster's is among the output devices")?;
        println!("cable {:?}", audio_capture::own_cable_of_output(&cable.id));
        let other = devices.iter().find(|d| audio_capture::own_cable_of_output(&d.id).is_none());
        if other.is_some_and(|d| Renderer::open_cable(&d.id, RATE, 40).is_some()) {
            return Err("another device was taken for a cable".into());
        }
        let output = Renderer::open_cable(&cable.id, RATE, 40)
            .ok_or("the output device is no cable any more")?
            .map_err(|e| format!("cannot take the microphone: {e}"))?;
        if !matches!(Renderer::open_cable(&cable.id, RATE, 40), Some(Err(_))) {
            return Err("two programs could take the microphone".into());
        }
        let mut producer = output.producer();
        let start = Instant::now();
        let mut sent = 0u64;
        while start.elapsed() < Duration::from_secs(u64::from(seconds)) {
            sleep(Duration::from_millis(7));
            let due = start.elapsed().as_secs_f64() * f64::from(RATE) * (1.0 + f64::from(ppm) / 1e6);
            // 7.5 ms: what one mSBC packet holds
            while (sent + 120) as f64 <= due {
                let tone = |i: u64| (std::f64::consts::TAU * HZ * (sent + i) as f64 / f64::from(RATE)).sin() * LOUD;
                let packet: Vec<i16> = (0..120).map(|i| tone(i).round() as i16).collect();
                if producer.push(&packet) != 120 {
                    return Err("the queue is full: nothing takes the audio".into());
                }
                sent += 120;
            }
        }
        let stats = output.stats();
        println!("{stats:?}");
        if let Some(e) = output.end_error() {
            return Err(e.into());
        }
        if stats.underruns + stats.dropped > 0 {
            return Err(format!("{} gaps, {} samples left out", stats.underruns, stats.dropped));
        }
        Ok(())
    }

    pub fn speaker(seconds: u32, ppm: i32) -> Result<(), String> {
        let options = CaptureOptions {
            preferred_rate: None,
            fill_silence: true,
            raw: false,
            silence_behind: false,
            low_latency: false,
        };
        let capture = Capture::open(&Source::Cable { number: None }, &options).map_err(|e| e.to_string())?;
        let format = capture.format();
        let loud = Loud::default();
        let running = capture.start(Box::new(loud.clone())).map_err(|e| e.to_string())?;
        println!("reading at {} Hz, {:?}", format.sample_rate, format.sample_format);
        let mut followed = 0;
        for _ in 0..seconds * 5 {
            sleep(Duration::from_millis(200));
            followed += u32::from(running.clock().follow(ppm));
            if running.ended() {
                return Err(format!("the cable went away: {:?}", running.end_reason()));
            }
        }
        for line in audio_capture::own_cable_lines() {
            println!("{line}");
        }
        println!(
            "{} frames of audio and {} of silence, {} gaps with {} frames; the clock followed in {} of {} moments",
            running.frames(),
            running.silence_frames(),
            running.discontinuities(),
            running.lost_frames(),
            followed,
            seconds * 5
        );
        if loud.0.load(Ordering::Relaxed) == 0 {
            return Err("only silence came".into());
        }
        Ok(())
    }
}
