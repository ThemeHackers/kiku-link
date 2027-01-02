//! What only some LE Audio cases look at.

use super::judge::{Decoded, sent_by_stream};
use super::{Left, cache, services, set, volume};
use crate::stage::Outcome;
use crate::wav::{self, Sound};
use crate::{regex, tone};

/// The address the device keeps while it advertises with private ones
const IDENTITY: &str = "00:A2:D0:00:00:12";
/// The SDU interval of frames of 7.5 ms
const SHORT_US: u32 = 7500;
/// How far the noise of Game Mode's codec is below the tone, at least
const LEAST_SNR_DB: f64 = 25.0;

/// How a stream is to be paced (Config QoS in the decoder's reports)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pace {
    /// GMAP's setting for a game terminal (GMAP 1.0, table 3.16)
    Game,
    /// One of BAP's low latency, with SDUs of this many microseconds
    LowLatency(u32),
    /// Neither: one that repeats what was lost
    Reliable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Special {
    /// BlueCaster's log has a line of this pattern
    Says(&'static str),
    /// ... or that of a device
    DeviceSays(&'static str),
    Paced(Pace),
    /// The adapter never frees the buffers of the second stream
    Stalled,
    /// The headphones come back with a new private address
    Private,
    /// ... but the link ends while it is encrypted again
    PrivateAndDropped,
    /// ... but they lost their key
    PrivateWithoutKey,
    /// Battery levels BlueCaster shows, in order
    Battery(&'static [u32]),
    /// The last one it shows
    BatteryEndsAt(u32),
    /// BlueCaster connects once the device asks to
    AskedToConnect,
    /// The sound of Game Mode's codec
    GameCodec,
    Set(set::Set),
    Volume(volume::Volume),
    /// The headphones used BlueCaster's service for media players
    Media(&'static [services::Media]),
    /// ... for calls
    Calls(services::Calls),
    Cache(cache::Cache),
}

impl Special {
    pub(super) fn check(self, left: &Left, sides: [Option<&Decoded>; 2], outcome: &mut Outcome) {
        let log = &left.bluecaster;
        let failures = &mut outcome.failures;
        match self {
            Special::Says(line) if regex(line).is_match(log) => {}
            Special::Says(line) => failures.push(format!("bluecaster.log: no \"{line}\"")),
            Special::DeviceSays(line) => {
                if !left.sinks.iter().any(|log| regex(line).is_match(log)) {
                    failures.push(format!("sink.log: no \"{line}\""));
                }
            }
            Special::Paced(pace) => {
                for (side, report) in ["sent", "received"].iter().zip(sides) {
                    let wrong = paced(pace, report.map_or("", |r| &r.text));
                    failures.extend(wrong.map(|wrong| format!("{side}: {wrong}")));
                }
            }
            Special::Stalled => failures.extend(stalled(log)),
            Special::Private => failures.extend(private(left, 1, 1)),
            Special::PrivateAndDropped => {
                let kept = "the link went down while the stored key secured it: bond kept";
                if !log.contains(kept) {
                    failures.push("BlueCaster did not keep the bond when the link went down during encryption".into());
                }
                failures.extend(private(left, 2, 1));
            }
            Special::PrivateWithoutKey => {
                if !log.contains("the device has no key for the stored bond (0x06): pairing again") {
                    failures.push("BlueCaster did not pair again when the headphones had no key".into());
                }
                failures.extend(private(left, 1, 2));
            }
            Special::Battery(levels) => {
                let shown = batteries(log);
                if shown != levels {
                    failures.push(format!("battery levels {shown:?}, expected {levels:?}"));
                }
            }
            Special::BatteryEndsAt(level) => {
                let shown = batteries(log);
                if shown.last() != Some(&level) {
                    failures.push(format!("battery levels {shown:?}, the last one should be {level}"));
                }
            }
            Special::AskedToConnect => {
                let asked = "(?s)Listening while idle: Listening.*asks to connect again.*\
                             The device asked to connect, connecting";
                if !regex(asked).is_match(log) {
                    failures.push("BlueCaster did not see the device ask to connect before connecting".into());
                }
            }
            Special::Set(set) => failures.extend(set::check(set, left)),
            Special::Volume(volume) => failures.extend(volume::check(volume, left)),
            Special::Media(did) => failures.extend(services::check_media(did, left)),
            Special::Calls(did) => failures.extend(services::check_calls(did, left)),
            Special::Cache(cache) => failures.extend(cache::check(cache, left)),
            Special::GameCodec => {
                for path in sides[1].iter().flat_map(|r| &r.wavs) {
                    let noise = wav::read(path).map(|sound| noise(&sound));
                    match noise {
                        Err(e) => failures.push(e),
                        Ok(noise) => {
                            let shown: Vec<_> = noise.iter().map(|db| format!("{db:.1} dB")).collect();
                            outcome.detail.push_str(&format!(" | SNR {}", shown.join(", ")));
                            if noise.len() != 2 || noise.iter().any(|db| *db < LEAST_SNR_DB) {
                                failures.push(format!("SNR {shown:?}, expected {LEAST_SNR_DB} dB or more"));
                            }
                        }
                    }
                }
            }
        }
    }
}

/// What is wrong with the pace of the streams in a report
fn paced(pace: Pace, report: &str) -> Option<String> {
    let line = regex(
        r"Config QoS: CIG \d+ CIS \d+, SDU interval (\d+) us, max SDU \d+, RTN (\d+), latency (\d+) ms, presentation delay (\d+) us",
    );
    let found = line.captures_iter(report).map(|c| c.extract::<4>().1.map(|n| n.parse::<u32>().unwrap_or(u32::MAX)));
    let mut settings = found.collect::<Vec<_>>();
    if let Pace::LowLatency(interval) = pace
        && interval > SHORT_US
    {
        // Those that were tried first
        settings.retain(|[interval, ..]| *interval != SHORT_US);
    }
    let fits = |&[interval, retries, latency, delay]: &[u32; 4]| match pace {
        Pace::Game => [interval, retries, latency, delay] == [SHORT_US, 1, 15, 10_000],
        // At most 20 ms; the device may want less
        Pace::LowLatency(wanted) => interval == wanted && retries != 1 && latency <= 20,
        Pace::Reliable => interval != SHORT_US && retries != 1,
    };
    match settings.iter().find(|s| !fits(s)) {
        Some([interval, retries, latency, delay]) => Some(format!(
            "not {pace:?}: an SDU every {interval} us, RTN {retries}, latency {latency} ms, presentation delay {delay} us"
        )),
        None => settings.is_empty().then(|| "no Config QoS in the report".into()),
    }
}

fn stalled(log: &str) -> Vec<String> {
    let mut failures = Vec::new();
    let mut sent: Vec<u32> = sent_by_stream(log).iter().map(|(_, sent, _)| *sent).collect();
    sent.sort_unstable();
    if sent.last().is_none_or(|n| *n < 400) {
        failures.push(format!("the CIS that completes did not play on: {sent:?} SDUs"));
    }
    if sent.first().is_none_or(|n| *n > 20) {
        failures.push(format!("the CIS without completions sent more than its queue: {sent:?} SDUs"));
    }
    if !regex(r"CIS 0x[0-9A-F]+: no SDU completed for \d+ s").is_match(log) {
        failures.push("the CIS without completions was not reported stalled".into());
    }
    if log.contains("ISO sending stalled") || log.contains("stream lost") {
        failures.push("the stream was given up although one CIS played".into());
    }
    failures
}

/// The device was known again. `moves`: how many new addresses it was seen
/// with; `pairings`: how often it was paired
fn private(left: &Left, moves: usize, pairings: usize) -> Vec<String> {
    let log = &left.bluecaster;
    let found = |pattern: &str, text: &str| -> Vec<String> {
        regex(pattern).captures_iter(text).map(|c| c[1].to_string()).collect()
    };
    let mut failures = Vec::new();
    let new = found("new address ([0-9A-F:]{17})", &left.sinks[0]);
    if left.addresses[0] == IDENTITY {
        failures.push("the headphones did not advertise with a private address".into());
    }
    for (line, what) in [
        (format!("has the identity address {IDENTITY}"), "learn the identity address"),
        (format!("resolves to {IDENTITY}"), "resolve a private address"),
        ("LE Audio stream restored".into(), "set up the stream again"),
    ] {
        if !log.contains(&line) {
            failures.push(format!("BlueCaster did not {what}"));
        }
    }
    let connects = found("connecting with ([0-9A-F:]{17})", log);
    if new.len() < moves {
        failures.push(format!("the headphones took {} new address(es), expected {moves}", new.len()));
    }
    for address in new.iter().take(moves).filter(|a| !connects.contains(a)) {
        failures.push(format!("BlueCaster did not connect to the new address {address}, but to {connects:?}"));
    }
    if let Some(first) = new.first()
        && !log.contains(&format!("advertises as {first} now (identity {IDENTITY})"))
    {
        failures.push(format!("BlueCaster did not see that the headphones have the new address {first}"));
    }
    let ids = found(r"LE Audio: \S+ ready \(device (\d+)\)", log);
    if ids.len() < 2 || ids.iter().any(|id| *id != ids[0]) {
        failures.push(format!("expected the same device number at each connection: {ids:?}"));
    }
    let paired = log.matches("paired and bonded").count();
    if paired != pairings {
        failures.push(format!("{paired} pairing(s), expected {pairings}"));
    }
    failures
}

fn batteries(log: &str) -> Vec<u32> {
    let line = regex(r"BAS: device \d+: battery \d+% \(reported (\d+)%\)");
    line.captures_iter(log).filter_map(|c| c[1].parse().ok()).collect()
}

/// How far everything but the test tone is below it, in the second in the
/// middle of each channel
fn noise(sound: &Sound) -> Vec<f64> {
    let rate = sound.rate as usize;
    let from = (sound.length() / 2).saturating_sub(rate / 2);
    let channels = sound.channels.iter().zip(tone::TEST_TONE);
    channels
        .map(|(samples, (hz, _))| {
            let part = &samples[from..(from + rate).min(samples.len())];
            // Whole periods of the tone: its sine and cosine are orthogonal
            let w = 2.0 * std::f64::consts::PI * hz / rate as f64;
            let sum = |f: fn(f64) -> f64| part.iter().enumerate().map(|(i, x)| x * f(w * i as f64)).sum::<f64>();
            let signal = 2.0 * (sum(f64::sin).powi(2) + sum(f64::cos).powi(2)) / part.len() as f64;
            let all: f64 = part.iter().map(|x| x * x).sum();
            10.0 * (signal / (all - signal).max(f64::MIN_POSITIVE)).log10()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::watch::Late;

    const NEW: &str = "4A:00:00:00:00:01";

    fn log() -> String {
        format!(
            "LE Audio: x ready (device 1)\nhas the identity address {IDENTITY}\npaired and bonded\n\
             advertises as {NEW} now (identity {IDENTITY})\n{NEW} resolves to {IDENTITY}\nconnecting with {NEW}\n\
             LE Audio: x ready (device 1)\nLE Audio stream restored\n"
        )
    }

    fn failures(special: Special, log: &str) -> Vec<String> {
        let sinks = vec![format!("BlueCaster LE: new address {NEW}\n")];
        let left =
            Left { bluecaster: log.into(), sinks, addresses: vec!["40:00:00:00:00:01".into()], late: Late::default() };
        let mut outcome = Outcome::default();
        special.check(&left, [None; 2], &mut outcome);
        outcome.failures
    }

    #[test]
    fn a_device_that_is_not_known_again_fails() {
        assert_eq!(failures(Special::Private, &log()), Vec::<String>::new());
        for (from, to, why) in [
            ("has the identity", "", "BlueCaster did not learn"),
            ("resolves to", "", "BlueCaster did not resolve"),
            ("connecting with", "", "BlueCaster did not connect"),
            ("advertises as", "", "BlueCaster did not see"),
            ("restored", "", "BlueCaster did not set up"),
            ("connecting with", "ready\nLE Audio: x ready (device 2)\nconnecting with", "expected the same device"),
            ("paired and bonded", "paired and bonded, paired and bonded", "2 pairing(s)"),
        ] {
            let failures = failures(Special::Private, &log().replacen(from, to, 1));
            assert!(failures.len() == 1 && failures[0].starts_with(why), "{from}: {failures:?}");
        }
        // The usual log is neither of these
        assert_eq!(failures(Special::PrivateWithoutKey, &log()).len(), 2);
        assert_eq!(failures(Special::PrivateAndDropped, &log()).len(), 2);
    }

    #[test]
    fn other_lines_are_looked_for() {
        let battery = "BAS: device 1: battery 80% (reported 80%)\nBAS: device 1: battery 55% (reported 55%)\n";
        assert_eq!(failures(Special::Battery(&[80, 55]), battery), Vec::<String>::new());
        assert_eq!(failures(Special::Battery(&[80]), battery).len(), 1);
        assert_eq!(failures(Special::BatteryEndsAt(55), battery), Vec::<String>::new());
        assert_eq!(failures(Special::BatteryEndsAt(80), battery).len(), 1);
        assert_eq!(failures(Special::Says("x"), "y").len(), 1);
        assert_eq!(failures(Special::AskedToConnect, "The device asked to connect, connecting").len(), 1);
        let stalled = "LE Audio: CIS 0x60: 500 SDUs sent, 500 completed, 0 late\n\
                       LE Audio: CIS 0x61: 6 SDUs sent, 0 completed, 0 late\nCIS 0x61: no SDU completed for 2 s\n";
        assert_eq!(failures(Special::Stalled, stalled), Vec::<String>::new());
        assert_eq!(failures(Special::Stalled, &stalled.replace("6 SDUs", "60 SDUs")).len(), 1);
        assert_eq!(failures(Special::Stalled, &format!("{stalled}stream lost")).len(), 1);
    }

    #[test]
    fn a_stream_with_another_pace_is_found() {
        let line = |[interval, retries, latency]: [u32; 3]| {
            format!(
                "    Config QoS: CIG 1 CIS 0, SDU interval {interval} us, max SDU 180, RTN {retries}, latency {latency} ms, presentation delay 10000 us\n"
            )
        };
        let (game, short, long, media) =
            (line([7500, 1, 15]), line([7500, 5, 15]), line([10000, 5, 20]), line([10000, 13, 100]));
        for (pace, report, good) in [
            (Pace::Game, game.clone(), true),
            (Pace::Game, format!("{game}{short}"), false),
            (Pace::Game, String::new(), false),
            (Pace::LowLatency(7500), short.clone(), true),
            (Pace::LowLatency(7500), game.clone(), false),
            (Pace::LowLatency(10000), format!("{short}{long}"), true),
            (Pace::LowLatency(10000), short.clone(), false),
            (Pace::LowLatency(10000), media.clone(), false),
            (Pace::Reliable, media, true),
            (Pace::Reliable, short, false),
        ] {
            assert_eq!(paced(pace, &report).is_none(), good, "{pace:?}: {report}");
        }
    }

    #[test]
    fn noise_is_measured() {
        let samples = |hz: f64, noise: f64| {
            let w = 2.0 * std::f64::consts::PI / 48000.0;
            (0..96000).map(|i| (w * hz * f64::from(i)).sin() + noise * (w * 5000.0 * f64::from(i)).sin()).collect()
        };
        let sound = Sound { rate: 48000, channels: vec![samples(1000.0, 0.1), samples(1500.0, 0.001)] };
        let [left, right] = noise(&sound)[..] else { panic!("two channels") };
        assert!((left - 20.0).abs() < 0.1 && (right - 60.0).abs() < 0.1, "{left} {right}");
    }
}
