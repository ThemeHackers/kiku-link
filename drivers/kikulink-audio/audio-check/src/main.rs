//! Plays to a cable and measures what comes out of it. Runs in the
//! test VM, also without a desktop (over SSH). README.md of the driver,
//! "Testing in the VM", lists the commands.

mod access;
mod compare;
mod ids;
mod reader;
mod rights;
mod stalls;
mod tone;
mod wasapi;
mod write;

use std::process::ExitCode;

use windows::Win32::Media::Audio::{eCapture, eRender};

use reader::Device;
use wasapi::{Format, Options, Render, now};

type Outcome = Result<(), String>;

const USAGE: &str = "audio-check list
audio-check ids
audio-check properties
audio-check formats
audio-check play shared|exclusive event|timer <seconds> [<rate>:<valid bits>[f][:<container bits>] [<period in us>]]
audio-check compare shared|exclusive event|timer <seconds> [<format> [<period in us>]]
audio-check pause <as compare>
audio-check loop <as compare>
audio-check both <as compare>
audio-check record <as play>
audio-check tone <as play>
audio-check restarts exclusive event|timer <times> [<format> [<period in us>]]
audio-check volume exclusive event|timer <seconds> [<format> [<period in us>]]
audio-check protected copy|digital|both <as compare>
audio-check rate exclusive|shared event|timer <seconds> <ppm>
audio-check status <seconds>
audio-check misuse
audio-check access
audio-check write <seconds> [<rate>:<valid bits>[:<container bits>] [<ppm> [play]]]
audio-check write-ends <seconds>
audio-check write-hang <seconds>
audio-check abandon [write]
audio-check meter <seconds>
audio-check cycle <times>
audio-check stalls <seconds>
With several cables, AUDIO_CHECK_CABLE is the number of the one to test.
AUDIO_CHECK_DEVICE is a part of another device's name, to test that one";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = wasapi::init().map_err(|e| e.to_string()).and_then(|()| match args.as_slice() {
        ["list"] => list(),
        ["ids"] => ids::list(),
        ["properties"] => ids::properties(),
        ["formats"] => formats(),
        ["play", mode, wake, seconds, rest @ ..] => {
            let options = options(mode, wake, rest)?;
            play(&options, seconds.parse().map_err(|_| USAGE)?)
        }
        ["record", mode, wake, seconds, rest @ ..] => {
            let options = options(mode, wake, rest)?;
            compare::record_only(&options, seconds.parse().map_err(|_| USAGE)?)
        }
        ["tone", mode, wake, seconds, rest @ ..] => {
            let options = options(mode, wake, rest)?;
            tone::record(&options, seconds.parse().map_err(|_| USAGE)?)
        }
        [command @ ("compare" | "pause" | "loop" | "both"), mode, wake, seconds, rest @ ..] => {
            let options = options(mode, wake, rest)?;
            // The engine lowers peaks close to full scale
            let headroom = if options.exclusive { 0 } else { 2 };
            let seconds = seconds.parse().map_err(|_| USAGE)?;
            match *command {
                "loop" | "both" => compare::through_the_cable(&options, seconds, headroom, *command == "both"),
                _ => compare::compare(&options, seconds, headroom, *command == "pause"),
            }
        }
        ["restarts", mode, wake, times, rest @ ..] => {
            let options = options(mode, wake, rest)?;
            compare::restarts(&options, times.parse().map_err(|_| USAGE)?)
        }
        ["volume", "exclusive", wake, seconds, rest @ ..] => {
            let options = options("exclusive", wake, rest)?;
            compare::volume(&options, seconds.parse().map_err(|_| USAGE)?)
        }
        ["protected", rights, mode, wake, seconds, rest @ ..] => {
            let options = options(mode, wake, rest)?;
            let rights = match *rights {
                "copy" => rights::Rights { copy_protect: true, no_digital_output: false },
                "digital" => rights::Rights { copy_protect: false, no_digital_output: true },
                "both" => rights::Rights { copy_protect: true, no_digital_output: true },
                _ => return Err(USAGE.into()),
            };
            let seconds = seconds.parse().map_err(|_| USAGE)?;
            if options.exclusive {
                compare::protected(&options, seconds, rights)
            } else {
                compare::protected_players(&options, rights)
            }
        }
        ["rate", mode, wake, seconds, ppm] => {
            let options = options(mode, wake, &[])?;
            rate(&options, seconds.parse().map_err(|_| USAGE)?, ppm.parse().map_err(|_| USAGE)?)
        }
        ["status", seconds] => status(seconds.parse().map_err(|_| USAGE)?),
        ["misuse"] => reader::misuse(),
        ["access"] => access::check(),
        ["write", seconds, rest @ ..] => {
            let format = Format::parse(rest.first().unwrap_or(&"48000:16:16")).filter(|f| !f.float).ok_or(USAGE)?;
            let ppm = rest.get(1).map_or(Ok(0.0), |ppm| ppm.parse()).map_err(|_| USAGE)?;
            let play = match rest.get(2..).unwrap_or_default() {
                [] => false,
                ["play"] => true,
                _ => return Err(USAGE.into()),
            };
            write::write(seconds.parse().map_err(|_| USAGE)?, &format, ppm, play)
        }
        ["write-ends", seconds] => write::ends(seconds.parse().map_err(|_| USAGE)?),
        ["write-hang", seconds] => write::hang(seconds.parse().map_err(|_| USAGE)?),
        ["abandon"] => reader::abandon(false),
        ["abandon", "write"] => reader::abandon(true),
        ["meter", seconds] => meter(seconds.parse().map_err(|_| USAGE)?),
        ["stalls", seconds] => stalls::stalls(seconds.parse().map_err(|_| USAGE)?),
        ["cycle", times] => cycle(times.parse().map_err(|_| USAGE)?),
        _ => Err(USAGE.into()),
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("FAIL: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Adds what was being done to an error
fn at<T>(what: &str, result: windows::core::Result<T>) -> Result<T, String> {
    result.map_err(|e| format!("{what}: {} (0x{:08X})", e.message(), e.code().0))
}

fn options(mode: &str, wake: &str, rest: &[&str]) -> Result<Options, String> {
    let exclusive = match mode {
        "exclusive" => true,
        "shared" => false,
        _ => return Err(USAGE.into()),
    };
    let event = match wake {
        "event" => true,
        "timer" => false,
        _ => return Err(USAGE.into()),
    };
    let format = match rest.first() {
        Some(text) => Format::parse(text).ok_or(USAGE)?,
        None if exclusive => Format { rate: 48_000, container: 32, valid: 24, float: false },
        None => at("mix format", wasapi::client(&wasapi::speaker()?).and_then(|c| wasapi::mix_format(&c)))?,
    };
    let period = rest.get(1).map_or(Ok(0), |us| us.parse::<i64>().map(|us| us * 10)).map_err(|_| USAGE)?;
    Ok(Options { exclusive, event, format, period })
}

fn list() -> Outcome {
    let all = |flow| at("enumerating endpoints", wasapi::endpoints(flow));
    for (name, device) in all(eRender)?.into_iter().chain(all(eCapture)?) {
        println!("{name}{}", wasapi::cable_of(&device).map_or(String::new(), |n| format!(", cable {n}")));
        let client = match wasapi::client(&device) {
            Ok(client) => client,
            Err(e) => {
                println!("  not usable: {e}");
                continue;
            }
        };
        match wasapi::mix_format(&client) {
            Ok(format) => println!("  engine format: {format}"),
            Err(e) => println!("  engine format: {e}"),
        }
        if let Ok((default, min)) = wasapi::periods(&client) {
            println!("  device period: {} us, minimum {} us", default / 10, min / 10);
        }
        match wasapi::engine_periods(&device) {
            Ok([default, step, min, max]) => {
                println!("  engine period: {default} frames ({min} to {max} in steps of {step})");
            }
            Err(e) => println!("  engine period: {e}"),
        }
    }
    Ok(())
}

fn formats() -> Outcome {
    let client = at("activating", wasapi::client(&wasapi::speaker()?))?;
    for rate in [44_100, 48_000, 88_200, 96_000, 176_400, 192_000] {
        for (valid, container, float) in
            [(16, 16, false), (24, 24, false), (24, 32, false), (32, 32, false), (32, 32, true)]
        {
            let format = Format { rate, container, valid, float };
            let answer = wasapi::takes(&client, &format);
            println!("{format}: {}", if answer.is_ok() { "yes".into() } else { format!("no (0x{:08X})", answer.0) });
        }
    }
    Ok(())
}

/// What every cable does, once a second, as a program without administrator
/// rights sees it
fn status(seconds: u32) -> Outcome {
    let cables = audio_cables::Cables::default();
    let numbers: Vec<u32> = cables.list().map_err(|e| e.to_string())?.iter().map(|c| c.number).collect();
    if numbers.is_empty() {
        return Err("there is no cable".into());
    }
    for number in &numbers {
        let device = audio_cables::private_device::StatusDevice::open(*number).map_err(|e| e.to_string())?;
        if !device.only_tells() {
            return Err(format!("the status device of cable {number} accepts more than questions"));
        }
    }
    for _ in 0..seconds {
        for number in &numbers {
            println!("cable {number}: {:?}", cables.status(*number).map_err(|e| e.to_string())?);
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
    println!("PASS: {} cables answer", numbers.len());
    Ok(())
}

/// Smallest, mean and largest of the gaps between times, in ms
fn gaps(times: &[u64]) -> String {
    let gaps: Vec<f64> = times.windows(2).map(|w| (w[1] - w[0]) as f64 / 10_000.0).collect();
    if gaps.is_empty() {
        return "none".into();
    }
    let min = gaps.iter().copied().fold(f64::MAX, f64::min);
    let max = gaps.iter().copied().fold(0.0, f64::max);
    format!("{min:.2} / {:.3} / {max:.2} ms (min / mean / max)", gaps.iter().sum::<f64>() / gaps.len() as f64)
}

/// The longest run of positions without a glitch: a client that misses an
/// event writes one buffer less, and its position falls behind by that much.
/// Also the number of glitches.
fn longest_run(points: &[(f64, u64)]) -> (&[(f64, u64)], usize) {
    let behind = |p: &(f64, u64)| p.1 as f64 / 1e7 - p.0;
    let mut runs = points.chunk_by(|a, b| (behind(b) - behind(a)).abs() < 0.001).collect::<Vec<_>>();
    runs.sort_by_key(|run| run.len());
    (runs.last().copied().unwrap_or_default(), runs.len().saturating_sub(1))
}

/// Rate of a line through the points, relative to 1, in parts per million,
/// and the largest distance of a point from it in ms
fn drift(points: &[(f64, u64)]) -> (f64, f64) {
    let first = points[0].1;
    let x: Vec<f64> = points.iter().map(|p| (p.1 - first) as f64 / 1e7).collect();
    let n = points.len() as f64;
    let (mx, my) = (x.iter().sum::<f64>() / n, points.iter().map(|p| p.0).sum::<f64>() / n);
    let (mut sxy, mut sxx) = (0.0, 0.0);
    for (x, p) in x.iter().zip(points) {
        sxy += (x - mx) * (p.0 - my);
        sxx += (x - mx) * (x - mx);
    }
    let slope = sxy / sxx;
    let worst = x.iter().zip(points).map(|(x, p)| (p.0 - my - slope * (x - mx)).abs()).fold(0.0, f64::max);
    ((slope - 1.0) * 1e6, worst * 1000.0)
}

/// Plays silence for `seconds` and compares the stream's clock with the
/// performance counter
fn play(options: &Options, seconds: u64) -> Outcome {
    play_at(options, seconds, 0.0)
}

/// As play(), while a reader makes the cable `ppm` faster
fn rate(options: &Options, seconds: u64, ppm: f64) -> Outcome {
    let reader = reader::Recorder::start(16)?;
    reader.set_rate((ppm * 1000.0) as i32)?;
    let result = play_at(options, seconds, ppm);
    reader.finish()?;
    result
}

/// `expected`: how much faster than the performance counter the stream has to
/// run, in ppm
fn play_at(options: &Options, seconds: u64, expected: f64) -> Outcome {
    let device = wasapi::speaker()?;
    let stream = at("opening the stream", Render::open(&device, options))?;
    println!(
        "{} {}, {}: buffer of {} frames, latency {} us",
        if options.exclusive { "exclusive" } else { "shared" },
        if options.event { "event-driven" } else { "timer-driven" },
        options.format,
        stream.buffer,
        at("latency", stream.latency())? / 10
    );
    at("first write", stream.write_silence(stream.buffer))?;
    let begin = now();
    // The cable's clock stands still while it waits: that is no wrong speed
    let cable = Device::open();
    let held = || cable.as_ref().ok().and_then(|d| d.status().ok()).map_or(0.0, |s| f64::from(s.held_ms) / 1000.0);
    let held_before = held();
    at("start", stream.start())?;
    let started = now();
    let (mut wakes, mut points, mut silent) = (Vec::new(), Vec::new(), 0);
    let mut next_point = begin + 10_000_000;
    while now() < begin + seconds * 10_000_000 {
        if !stream.wait() {
            silent += 1;
            if silent == 3 {
                return Err("no event for 3 seconds".into());
            }
            continue;
        }
        wakes.push(now());
        let room = at("padding", stream.room())?;
        at("write", stream.write(room, |data| data.fill(0)))?;
        if now() >= next_point {
            let (position, time) = at("position", stream.position())?;
            // In the PC's time, as if the cable had not waited
            points.push((position + held() - held_before, time));
            next_point += 1_000_000;
        }
    }
    let last = at("position", stream.position())?;
    let waited = held() - held_before;
    let stopping = now();
    at("stop", stream.stop())?;
    let stopped = now();
    println!("start took {:.1} ms, stop {:.1} ms", (started - begin) as f64 / 1e4, (stopped - stopping) as f64 / 1e4);
    println!("wake-ups: {}, {}", wakes.len(), gaps(&wakes));
    let took = (last.1 - begin) as f64 / 1e7;
    println!("position after {took:.3} s: {:.3} s; the cable waited {waited:.3} s", last.0);
    if waited > 0.0 {
        // A device that plays, started within the first 50 ms
        let faster = took * expected / 1e6;
        if (took + faster - waited - last.0).abs() >= 0.05 {
            return Err("the stream runs at the wrong speed".into());
        }
        println!("the stream is behind only by the time the cable waited");
        if points.len() < 3 {
            return Err("too few positions to measure the rate".into());
        }
        // The driver tells whole milliseconds, so short runs say little
        let span = (points[points.len() - 1].1 - points[0].1) as f64 / 1e7;
        let ((ppm, worst), allowed) = (drift(&points), 50.0 + 3000.0 / span);
        println!(
            "clock without the waits: {ppm:+.1} ppm over {span:.1} s (expected {expected:+.0}, allowed {allowed:.0} \
             off), at most {worst:.3} ms off the line"
        );
        if (ppm - expected).abs() > allowed {
            return Err("the stream runs at the wrong speed".into());
        }
        println!("PASS");
        return Ok(());
    }
    let (run, glitches) = longest_run(&points);
    if run.len() < 3 {
        return Err("too few positions to measure the rate".into());
    }
    let (ppm, worst) = drift(run);
    println!(
        "clock: {ppm:+.2} ppm against the performance counter over {:.1} s, at most {worst:.3} ms off the line; \
         glitches: {glitches}",
        (run[run.len() - 1].1 - run[0].1) as f64 / 1e7
    );
    // Seconds are too short to tell small differences in a VM
    if (ppm - expected).abs() > 100.0 {
        return Err("the stream runs at the wrong speed".into());
    }
    println!("PASS");
    Ok(())
}

/// Opens, runs, pauses, resets and closes streams of both modes
fn cycle(times: u32) -> Outcome {
    let device = wasapi::speaker()?;
    let mix = at("mix format", wasapi::client(&device).and_then(|c| wasapi::mix_format(&c)))?;
    let exclusive = Format { rate: 48_000, container: 32, valid: 24, float: false };
    for i in 0..times {
        for (is_exclusive, event) in [(false, true), (false, false), (true, true), (true, false)] {
            let format = if is_exclusive { exclusive } else { mix };
            let what = format!("round {i}, exclusive {is_exclusive}, event {event}");
            let options = Options { exclusive: is_exclusive, event, format, period: 0 };
            let stream = at(&what, Render::open(&device, &options))?;
            for _ in 0..3 {
                at(&what, stream.write_silence(stream.buffer))?;
                at(&what, stream.start())?;
                for _ in 0..3 {
                    if !stream.wait() {
                        return Err(format!("{what}: no event"));
                    }
                    at(&what, stream.room().and_then(|room| stream.write(room, |data| data.fill(0))))?;
                }
                at(&what, stream.stop())?;
                at(&what, stream.reset())?;
            }
        }
    }
    println!("PASS: {times} rounds");
    Ok(())
}

/// The loudest sample any program plays on the device
fn meter(seconds: u32) -> Outcome {
    let device = wasapi::speaker()?;
    let mut peak = 0.0f32;
    for _ in 0..seconds * 100 {
        peak = peak.max(at("peak", wasapi::peak(&device))?);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    println!("peak: {peak:.3}");
    Ok(())
}
