//! Sound from another PC: a second core without Bluetooth sends the test
//! tone over UDP, on this PC, and the first one streams it to the headphones.

use std::hash::{BuildHasher, RandomState};
use std::net::UdpSocket;
use std::time::Duration;

use super::devices::Devices;
use super::{judge, sbc_stream, start_core, to_headphones, words};
use crate::case::Heard;
use crate::process::{Exit, Running, wait_for};
use crate::stage::{Outcome, Stage};
use crate::{checks, read_text, regex, sound, wav};

/// Written once the stream takes its sound from the link. Before that the
/// receiving core would play what arrives on this PC
const READS_THE_LINK: &str = "audio source: PC audio link at";

pub fn free_udp_port() -> Result<String, String> {
    let socket = UdpSocket::bind("127.0.0.1:0").and_then(|s| s.local_addr());
    socket.map(|a| a.port().to_string()).map_err(|e| format!("no UDP port: {e}"))
}

/// A key for this run
pub fn new_key() -> String {
    (0..4u8).map(|i| format!("{:016x}", RandomState::new().hash_one(i))).collect()
}

/// Starts the core that sends
pub fn send(
    stage: &Stage,
    tag: &str,
    port: &str,
    instance: u16,
    seconds: u32,
    more: &[&str],
    env: &[(&str, &str)],
) -> Result<Running, String> {
    let mut args = words(&["--cli", "--pc-link-send", "127.0.0.1", "--pc-link-port", port, "--test-tone"]);
    args.extend(words(&["--duration", &seconds.to_string()]));
    args.extend(words(more));
    let instance = format!("emu-pc-link-sender-{instance}");
    let env = [&[("BLUECASTER_INSTANCE", instance.as_str())][..], env].concat();
    start_core(stage, tag, "config-sender", &args, &env)
}

/// Waits until the receiving core takes its sound from the link; whether it
/// does
pub fn read_by(stage: &Stage, core: &mut Running) -> bool {
    let log = stage.out.join("bluecaster.log");
    let reads = || read_text(&log).contains(READS_THE_LINK);
    wait_for(Duration::from_secs(60), || (reads() || core.ended().is_some()).then_some(()));
    reads()
}

/// Starts the core that receives, streaming to the headphones
fn receive(stage: &Stage, devices: &Devices, port: &str, seconds: u32, more: &[&str]) -> Result<Running, String> {
    let mut args = to_headphones(devices, seconds);
    args.extend(words(&["-m", "pc_link", "--pc-link-port", port]));
    args.extend(words(more));
    let instance = format!("emu-pc-link-{}", devices.number());
    start_core(stage, "bluecaster", "config", &args, &[("BLUECASTER_INSTANCE", &instance)])
}

pub fn run(stage: &Stage) -> Result<Outcome, String> {
    let (port, key) = (free_udp_port()?, new_key());
    // In place of a pairing: the same key on both
    let pairing = ["--pc-link-key", key.as_str()];
    let seconds = stage.options.duration;
    let mut devices = Devices::start(stage, &Devices::with_headphones(None))?;
    let mut core = receive(stage, &devices, &port, seconds, &pairing)?;
    let log = || read_text(&stage.out.join("bluecaster.log"));
    read_by(stage, &mut core);
    // It outlasts the stream
    let mut sender = send(stage, "sender", &port, devices.number(), seconds + 24, &pairing, &[])?;
    let mut outcome = Outcome::default();
    judge::exited(core.finish(Duration::from_secs(u64::from(seconds) + 90)), &mut outcome);
    if let Some(exit) = sender.ended() {
        outcome.failures.push(format!("the sending core ended early ({exit})"));
    }
    sender.kill();
    devices.stop();
    let heard = Heard::While(f64::from(seconds) - 0.5);
    checks::stream(stage, &sbc_stream(48000, seconds, heard), &mut outcome);
    judge::prefix(&mut outcome, "headset", 0);
    let log = log();
    let failures = &mut outcome.failures;
    if !log.contains("pc link: listening on UDP port") {
        failures.push("the receiving core did not listen".into());
    }
    if !log.contains(READS_THE_LINK) {
        failures.push("the stream did not take its sound from the link".into());
    }
    match judge::dry(&log, "PC audio link") {
        Some((dry, dropped)) => {
            outcome.detail += &format!(" || link: {dry} underruns, {dropped} frames dropped");
            if dry > 0 {
                failures.push(format!("the link ran dry {dry} times while the other core sent"));
            }
        }
        None => failures.push("no \"PC audio link stopped\" line".into()),
    }
    let sent = read_text(&stage.out.join("sender.log"));
    if !sent.contains("pc link: sending, answered true") {
        failures.push("sender: the receiving core never answered".into());
    }
    if sent.lines().any(|line| line.starts_with("pc link: ") && line.contains("error")) {
        failures.push("sender: an error state".into());
    }
    Ok(outcome)
}

/// How long each sender sends: paired with the code, again from the stored
/// pairing, and one the receiving core does not know
const PAIRED_S: u32 = 10;
const STORED_S: u32 = 8;
const UNKNOWN_S: u32 = 7;

struct Sent {
    exit: Exit,
    log: String,
}

pub fn run_paired(stage: &Stage) -> Result<Outcome, String> {
    let port = free_udp_port()?;
    let seconds = PAIRED_S + STORED_S + UNKNOWN_S + 14;
    let mut devices = Devices::start(stage, &Devices::with_headphones(None))?;
    let mut core = receive(stage, &devices, &port, seconds, &["--pc-link-pairing"])?;
    let log = || read_text(&stage.out.join("bluecaster.log"));
    // The code is shown some ms before the stream opens
    let shown = regex(r"(?m)^pc link: pairing code (\d{6}) for");
    let code = wait_for(Duration::from_secs(60), || {
        let log = log();
        log.contains(READS_THE_LINK).then(|| shown.captures(&log).map(|c| c[1].to_string())).flatten()
    });
    let code = code.ok_or("no pairing code, or the stream never took its sound from the link")?;
    let sender = |tag: &str, more: &[&str], seconds: u32| -> Result<Sent, String> {
        let mut core = send(stage, tag, &port, devices.number(), seconds, more, &[])?;
        let exit = core.finish(Duration::from_secs(u64::from(seconds) + 30));
        Ok(Sent { exit, log: read_text(&stage.out.join(format!("{tag}.log"))) })
    };
    let paired = sender("sender-paired", &["--pc-link-pair", &code], PAIRED_S)?;
    let stored = sender("sender-stored", &[], STORED_S)?;
    // Its settings still list the other PC, but its keys and its own identity
    // are gone
    let keys = stage.out.join("config-sender").join("pairing");
    std::fs::remove_dir_all(&keys).map_err(|e| format!("{}: {e}", keys.display()))?;
    let without_keys = sender("sender-no-keys", &[], 3)?;
    let unknown = sender("sender-unknown", &["--pc-link-key", &new_key()], UNKNOWN_S)?;
    let mut outcome = Outcome::default();
    if core.ended().is_some() {
        outcome.failures.push("the receiving core ended before the senders".into());
    }
    judge::exited(core.finish(Duration::from_secs(u64::from(seconds) + 90)), &mut outcome);
    devices.stop();
    // Where the tone has to be follows below
    checks::stream(stage, &sbc_stream(48000, seconds, Heard::Unchecked), &mut outcome);
    judge::prefix(&mut outcome, "headset", 0);
    let mut notes = Vec::new();
    judge_senders(&paired, &stored, &without_keys, &unknown, &mut notes, &mut outcome.failures);
    let report = crate::report::parse(&read_text(&stage.out.join("received_report.txt")));
    let sound = report.wav.ok_or("no decoded WAV of the received side".to_string()).and_then(|w| wav::read(&w));
    match sound {
        Ok(sound) => {
            let runs = sound::stretches(&sound);
            let said: Vec<_> = runs.iter().map(|(at, length)| format!("{at:.1} s for {length:.1} s")).collect();
            notes.push(format!("tone from {}", said.join(", ")));
            // The first one loses the start of the stream; nothing from the
            // unknown one
            let long = |i: usize, least: f64| runs.get(i).is_some_and(|(_, length)| *length >= least);
            if runs.len() != 2 || !long(0, f64::from(PAIRED_S) - 4.0) || !long(1, f64::from(STORED_S) - 1.5) {
                let expected = format!("expected 2 of about {PAIRED_S} and {STORED_S} s");
                outcome.failures.push(format!("headset: the tone in {} stretch(es), {expected}", runs.len()));
            }
        }
        Err(e) => outcome.failures.push(format!("headset: {e}")),
    }
    if let Some((dry, dropped)) = judge::dry(&log(), "PC audio link") {
        notes.push(format!("link: {dry} underruns, {dropped} frames dropped"));
    }
    outcome.detail += &format!(" || {}", notes.join(" | "));
    Ok(outcome)
}

fn judge_senders(
    paired: &Sent,
    stored: &Sent,
    without_keys: &Sent,
    unknown: &Sent,
    notes: &mut Vec<String>,
    failures: &mut Vec<String>,
) {
    let totals = regex(r"(?m)^pc link: totals: (\d+) packets, (\d+) lost, answered (\w+)");
    let answered = |sent: &Sent| sent.log.contains("pc link: sending, answered true");
    for (tag, sent) in [("paired", paired), ("stored", stored), ("unknown", unknown)] {
        let counted = totals.captures(&sent.log);
        let said = counted.as_ref().map_or("no totals", |c| c.get(0).map_or("", |m| m.as_str()));
        notes.push(format!("{tag}: exit {}, {}", sent.exit, said.trim_start_matches("pc link: totals: ")));
        let good = sent.exit.ok() && answered(sent) && counted.is_some_and(|c| &c[2] == "0");
        if tag != "unknown" && !good {
            failures.push(format!("sender {tag}: exit {}, answered {}, {said}", sent.exit, answered(sent)));
        }
    }
    if answered(unknown) {
        failures.push("a PC the receiving core does not know was answered".into());
    }
    if !paired.log.contains("pc link: paired") {
        failures.push("sender paired: no \"pc link: paired\"".into());
    }
    notes.push(format!("without keys: exit {}", without_keys.exit));
    if without_keys.exit != Exit::Code(Some(2)) || !without_keys.log.contains("no PC paired in the settings folder") {
        failures.push(format!("sender without its keys: exit {}, expected 2 and \"no PC paired\"", without_keys.exit));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answered_stranger_or_a_lost_packet_fails() {
        let sent = |code, log: &str| Sent { exit: Exit::Code(Some(code)), log: log.into() };
        let good =
            "pc link: paired\npc link: sending, answered true\npc link: totals: 900 packets, 0 lost, answered true\n";
        let ignored = "pc link: sending, answered false\npc link: totals: 700 packets, 0 lost, answered false\n";
        let judge = |paired: &str, keys_exit, unknown: &str| {
            let (keys, mut failures) = (sent(keys_exit, "no PC paired in the settings folder"), Vec::new());
            judge_senders(&sent(0, paired), &sent(0, good), &keys, &sent(0, unknown), &mut Vec::new(), &mut failures);
            failures
        };
        assert_eq!(judge(good, 2, ignored), Vec::<String>::new());
        assert_eq!(judge(good, 2, good), ["a PC the receiving core does not know was answered"]);
        assert_eq!(judge(good, 0, ignored).len(), 1);
        assert_eq!(judge(&good.replace("0 lost", "3 lost"), 2, ignored).len(), 1);
        assert_eq!(judge("", 2, ignored).len(), 2);
        assert!(new_key().len() == 64 && new_key() != new_key());
    }
}
