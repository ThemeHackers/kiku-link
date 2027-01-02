//! BlueCaster's A2DP sink tool: an emulated phone (`bluecaster-emu-phone`)
//! plays to it, or another BlueCaster sends over the network.
//!
//! The phone plays what BlueCaster itself sent to the emulated headphones in
//! a case of the `codecs` suite, which runs first: what the tool decodes must
//! be the test tone again.
//!
//! - this file: the cases with one adapter
//! - `devices.rs`: the emulated devices, and the stream for the phone
//! - `judge.rs`: what must be true afterwards
//! - `second.rs`: the tool on a second adapter
//! - `broadcast.rs`: what the tool receives goes on to an Auracast broadcast
//! - `pc_link.rs`: sound from another PC

mod broadcast;
pub mod devices;
pub mod judge;
pub(crate) mod pc_link;
mod second;

use std::path::Path;
use std::time::Duration;

use devices::{Devices, Phone, record};

use crate::case::{Heard, StreamCheck};
use crate::process::Running;
use crate::stage::{Outcome, Stage};
use crate::{SINK_ADDRESS, checks, multi, read_text, regex, tone, wav};

/// Google's Opus is offered only when chosen
const WITH_OPUS: [&str; 2] = ["--sink-codecs", "sbc,aac,aptx,aptxhd,aptxll,faststream,opus,opus05,ssc"];
/// The headphones' stream runs by then
pub const PHONE_DELAY_S: f64 = 4.0;
const VOLUME: f64 = 64.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SinkCase {
    /// The phone plays the stream of this case of the `codecs` suite, and the
    /// tool names the codec like this
    Codec {
        source: &'static str,
        said: &'static str,
        lead_byte: bool,
    },
    /// The phone sets the volume halfway
    Volume,
    /// The phone's clock is off by this, in ppm. The playout follows it
    /// without clicks
    Clock(f64),
    /// The phone prefers Opus to aptX HD; whether the tool offers Opus
    PrefersOpus {
        offered: bool,
    },
    /// BlueCaster plays to the headphones meanwhile
    Concurrent,
    /// BlueCaster plays to the headphones what the phone sends
    Relay {
        source: &'static str,
        said: &'static str,
        rate: Option<u32>,
    },
    SecondAdapter(second::What),
    /// BlueCaster broadcasts what the phone sends
    Broadcast {
        /// The tool is on a second adapter
        second_adapter: bool,
    },
    /// Another PC sends the sound; whether the two have to pair first
    PcLink {
        paired: bool,
    },
}

pub use second::What;

/// Starts a core; `{out}` in the arguments is the case's folder
pub fn start_core(
    stage: &Stage,
    name: &str,
    config: &str,
    args: &[String],
    env: &[(&str, &str)],
) -> Result<Running, String> {
    start_core_with(stage, name, &stage.out.join(config), args, env)
}

/// The same with a settings folder anywhere
fn start_core_with(
    stage: &Stage,
    name: &str,
    settings: &Path,
    args: &[String],
    env: &[(&str, &str)],
) -> Result<Running, String> {
    let out = stage.out.to_string_lossy();
    let args: Vec<String> = args.iter().map(|a| a.replace("{out}", &out)).collect();
    stage.core(name, settings, &args, env)
}

pub fn words(words: &[&str]) -> Vec<String> {
    words.iter().map(|w| w.to_string()).collect()
}

pub fn run(stage: &Stage, case: SinkCase) -> Result<Outcome, String> {
    match case {
        SinkCase::Codec { source, said, lead_byte } => {
            let opus = source == "opus";
            plain(stage, &[source], Plain { said, played: 0, opus, lead_byte, volume: false })
        }
        SinkCase::Volume => {
            plain(stage, &["sbc"], Plain { said: "SBC, ", played: 0, opus: false, lead_byte: false, volume: true })
        }
        SinkCase::PrefersOpus { offered } => {
            let (said, played) = if offered { ("Opus, ", 0) } else { ("aptX HD, ", 1) };
            plain(stage, &["opus", "aptxhd"], Plain { said, played, opus: offered, lead_byte: false, volume: false })
        }
        SinkCase::Clock(ppm) => clock(stage, ppm),
        SinkCase::Concurrent => beside_headphones(stage, "aac", "AAC, ", None, false),
        SinkCase::Relay { source, said, rate } => beside_headphones(stage, source, said, rate, true),
        SinkCase::SecondAdapter(what) => second::run(stage, what),
        SinkCase::Broadcast { second_adapter } => broadcast::run(stage, second_adapter),
        SinkCase::PcLink { paired: false } => pc_link::run(stage),
        SinkCase::PcLink { paired: true } => pc_link::run_paired(stage),
    }
}

/// A case with only the phone and the tool
struct Plain {
    said: &'static str,
    /// Which one of its streams the phone ends up with
    played: usize,
    /// The tool offers Google's Opus
    opus: bool,
    lead_byte: bool,
    volume: bool,
}

fn plain(stage: &Stage, sources: &[&str], what: Plain) -> Result<Outcome, String> {
    let streams = sources.iter().map(|s| record(stage, s, stage.options.duration)).collect::<Result<Vec<_>, _>>()?;
    let played = &streams[what.played];
    let phone = Phone {
        volume_at: what.volume.then_some(played.seconds / 2.0),
        lead_byte: what.lead_byte,
        ..Phone::plays(&streams)
    };
    let mut devices = Devices::start(stage, &Devices::only(phone))?;
    let duration = (played.seconds + 2.0) as u32;
    let mut args =
        words(&["--cli", "--hci-tcp", &devices.port(), "--a2dp-sink", "--sink-output", "{out}/sink-out.wav"]);
    args.extend(words(&["--duration", &duration.to_string(), "--hci-capture-keep", "audio"]));
    args.extend(words(&["--hci-capture", "{out}/bluecaster.pklg"]));
    if what.opus {
        args.extend(words(&WITH_OPUS));
    }
    let limit = Duration::from_secs_f64(played.seconds + 90.0);
    let mut outcome = Outcome::default();
    judge::exited(start_core(stage, "bluecaster", "config", &args, &[])?.finish(limit), &mut outcome);
    devices.stop();
    let (log, phone) = (read_text(&stage.out.join("bluecaster.log")), read_text(&stage.out.join("phone.log")));
    if what.volume {
        volume(stage, &log, &phone, played.packets, &mut outcome);
        return Ok(outcome);
    }
    judge::tool(&stage.out, &log, &phone, what.said, played.packets, &mut outcome);
    let offered = regex(r"(?m)A2DP sink: on, discoverable for \d+ s, \d+ of \d+ endpoint\(s\): (.*)$").captures(&log);
    let failures = &mut outcome.failures;
    match offered.as_ref().map(|c| c[1].trim_end().split(", ").collect::<Vec<_>>()) {
        None => failures.push("no line of the endpoints the tool offers".into()),
        Some(offered) if offered.contains(&"Opus") != what.opus => {
            failures.push(format!("Opus {}: {offered:?}", if what.opus { "not offered" } else { "offered" }));
        }
        Some(offered) if !offered.contains(&"Opus 05") => failures.push(format!("Opus 05 not offered: {offered:?}")),
        Some(_) => {}
    }
    if phone.contains("trying the next one") != (what.played > 0) {
        failures.push(if what.played > 0 { "the phone did not fall back" } else { "the phone fell back" }.into());
    }
    Ok(outcome)
}

/// The tone at full level in the first quarter, and as loud as the tool's
/// volume curve says in the last one
fn volume(stage: &Stage, log: &str, phone: &str, packets: usize, outcome: &mut Outcome) {
    let failures = &mut outcome.failures;
    if !phone.contains(&format!("phone: volume {VOLUME} set")) {
        failures.push("the phone did not set the volume".into());
    }
    if !log.contains(&format!("A2DP sink: the source set the volume to {VOLUME}")) {
        failures.push("BlueCaster did not take the volume".into());
    }
    let got = judge::totals(log).map(|t| t.packets);
    if got != Some(packets as u64) {
        failures.push(format!("not every packet arrived ({got:?} of {packets})"));
    }
    let sound = match wav::read(&stage.out.join("sink-out.wav")) {
        Ok(sound) if sound.channels.len() == 2 && sound.length() >= 2 * sound.rate as usize => sound,
        Ok(_) => return failures.push("no stereo WAV of 2 s or more".into()),
        Err(e) => return failures.push(e),
    };
    // crates/app/core/src/sink.rs
    let quieter = (VOLUME / 127.0).powi(2);
    let (length, half_second) = (sound.length(), sound.rate as usize / 2);
    let mut notes = Vec::new();
    for (name, start, gain) in [("first quarter", length / 8, 1.0), ("last quarter", length * 6 / 8, quieter)] {
        for (samples, (hz, amplitude)) in sound.channels.iter().zip(tone::TEST_TONE) {
            let expected = amplitude * gain;
            let (ok, said) = tone::block(&samples[start..start + half_second], sound.rate, &[(hz, expected)]);
            if !ok {
                failures.push(format!("{name}: {said}, expected amp {expected:.3}"));
            }
            notes.push(format!("{name}: {said}"));
        }
    }
    outcome.detail = notes.join("; ");
}

/// Long enough for the correction to settle: it takes up an offset in about
/// two minutes, slowly on purpose
const CLOCK_SECONDS: u32 = 150;

fn clock(stage: &Stage, ppm: f64) -> Result<Outcome, String> {
    let stream = record(stage, "sbc", CLOCK_SECONDS)?;
    let phone = Phone { clock_ppm: ppm, ..Phone::plays(std::slice::from_ref(&stream)) };
    let mut devices = Devices::start(stage, &Devices::only(phone))?;
    let duration = (stream.seconds + 2.0) as u32;
    let mut args =
        words(&["--cli", "--hci-tcp", &devices.port(), "--a2dp-sink", "--sink-output", "{out}/sink-out.wav"]);
    args.extend(words(&["--duration", &duration.to_string()]));
    let limit = Duration::from_secs_f64(stream.seconds + 90.0);
    let mut outcome = Outcome::default();
    // The WAV as an output plays it
    let mut core = start_core(stage, "bluecaster", "config", &args, &[("BLUECASTER_SINK_PACED_WAV", "1")])?;
    judge::exited(core.finish(limit), &mut outcome);
    devices.stop();
    judge::clock(&stage.out, ppm, stream.packets, &mut outcome);
    Ok(outcome)
}

/// The arguments of a core that streams to the headphones, as in the suite
/// `codecs`
fn to_headphones(devices: &Devices, duration: u32) -> Vec<String> {
    let mut args = words(&["--cli", "--hci-tcp", &devices.port(), "-d", SINK_ADDRESS, "-c", "sbc", "--test-tone"]);
    args.extend(words(&["--duration", &duration.to_string(), "--hci-capture-keep", "audio"]));
    args.extend(words(&["--hci-capture", "{out}/bluecaster.pklg"]));
    args
}

/// The check of the headphones' SBC stream
fn sbc_stream(rate: u32, seconds: u32, heard: Heard) -> StreamCheck {
    let config = multi::config(if rate == 44100 { "sbc-44k" } else { "sbc" });
    StreamCheck { seconds: Some(seconds), heard, ..StreamCheck::of(config) }
}

/// BlueCaster streams SBC to the headphones: the test tone, or with `relay`
/// what the phone sends to the tool meanwhile
fn beside_headphones(
    stage: &Stage,
    source: &str,
    said: &str,
    rate: Option<u32>,
    relay: bool,
) -> Result<Outcome, String> {
    let stream = record(stage, source, stage.options.duration)?;
    let phone = Phone { delay_s: PHONE_DELAY_S, ..Phone::plays(std::slice::from_ref(&stream)) };
    let mut devices = Devices::start(stage, &Devices::with_headphones(Some(phone)))?;
    let duration = (PHONE_DELAY_S + stream.seconds + if relay { 3.0 } else { 4.0 }) as u32;
    let mut args = to_headphones(&devices, duration);
    args.extend(words(&["--a2dp-sink", "--sink-output", "{out}/sink-out.wav"]));
    if relay {
        args.extend(words(&["-m", "bluetooth"]));
    }
    args.extend(rate.into_iter().flat_map(|r| ["--rate".to_string(), r.to_string()]));
    let limit = Duration::from_secs(u64::from(duration) + 90);
    let mut outcome = Outcome::default();
    judge::exited(start_core(stage, "bluecaster", "config", &args, &[])?.finish(limit), &mut outcome);
    devices.stop();
    let heard = if relay { Heard::While(stream.seconds) } else { Heard::Throughout };
    // The phone configured the tool, too, which BlueCaster's capture shows
    let check = StreamCheck { configured_by_others: 1, ..sbc_stream(rate.unwrap_or(48000), duration, heard) };
    checks::stream(stage, &check, &mut outcome);
    if !relay {
        let sent = read_text(&stage.out.join("sent_report.txt"));
        if !regex(r"=== Stream 2 .*\r?\n  Configuration : AAC").is_match(&sent) {
            outcome.failures.push("sent: the second stream is not the phone's AAC configuration".into());
        }
    }
    judge::prefix(&mut outcome, "headset", 0);
    let mut tool = Outcome::default();
    let (log, phone) = (read_text(&stage.out.join("bluecaster.log")), read_text(&stage.out.join("phone.log")));
    if relay {
        judge::relay(&stage.out, &log, &phone, said, stream.packets, &mut tool);
    } else {
        judge::tool(&stage.out, &log, &phone, said, stream.packets, &mut tool);
        if !log.contains("A2DP sink: decoding") {
            tool.failures.push("the tool decoded nothing".into());
        }
    }
    judge::add(&mut outcome, "phone", tool);
    Ok(outcome)
}
