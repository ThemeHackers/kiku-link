//! `bluecaster-sink`, the receiver that measures BlueCaster's stream: both
//! must tell the same of it, and the receiver must have got every packet.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::Duration;

use regex::Regex;

use crate::process::{Command, Exit, Running, wait_for};
use crate::sink::judge::END_GAP_S;
use crate::sink::words;
use crate::stage::{Outcome, Stage};
use crate::tone::{self, TEST_TONE};
use crate::{BLUECASTER_ADDRESS, SINK_ADDRESS, read_text, regex, wav};

const START: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    /// BlueCaster is told the receiver's address
    Asked,
    /// BlueCaster looks for it on the network
    Found,
    /// It gets another MTU and only this codec over the network first
    Configured,
    /// Both start a second time, and are still paired
    Twice,
}

/// One stream to the receiver
#[derive(Debug, Clone, Copy)]
pub struct ReceiverCase {
    /// As `-c` takes it
    pub codec: &'static str,
    /// Its name in the statistics
    pub said: &'static str,
    pub how: How,
}

const MTU_BEFORE: u16 = 1005;
const MTU_CONFIGURED: u16 = 800;

pub fn run(stage: &Stage, case: ReceiverCase) -> Result<Outcome, String> {
    let rounds: &[&str] = if case.how == How::Twice { &["", "-again"] } else { &[""] };
    let mut outcome = Outcome::default();
    let mut key_files = Vec::new();
    for round in rounds {
        let (mut controllers, ports) = stage.controllers(&[BLUECASTER_ADDRESS, SINK_ADDRESS])?;
        let adapter = ["--transport".to_string(), format!("tcp:127.0.0.1:{}", ports[1])];
        let one = stream(stage, case, round, &adapter, ports[0])?;
        controllers.stop();
        outcome.failures.extend(one.failures);
        outcome.detail = one.detail;
        key_files.push(read_text(&stage.out.join("receiver_keys.json")));
    }
    if !key_files[0].contains(BLUECASTER_ADDRESS) {
        outcome.failures.push("the receiver kept no key".into());
    }
    // A new pairing would have given another key
    if key_files.iter().any(|k| *k != key_files[0]) {
        outcome.failures.push("the second connection needed a new pairing".into());
    }
    Ok(outcome)
}

/// A running receiver
struct Receiver {
    running: Running,
    log: PathBuf,
    /// Of its statistics
    port: u16,
}

impl Receiver {
    fn start(stage: &Stage, case: ReceiverCase, round: &str, adapter: &[String]) -> Result<Receiver, String> {
        let file = |name: &str| stage.out.join(name).to_string_lossy().into_owned();
        // Only the search needs the network
        let network = if case.how == How::Found { "0.0.0.0" } else { "127.0.0.1" };
        let mut args = adapter.to_vec();
        args.extend(words(&["--bind", network, "--port", "0", "--verbose", "--mtu", &MTU_BEFORE.to_string()]));
        args.extend(words(&["--keys", &file("receiver_keys.json"), "--csv", &file(&format!("receiver{round}.csv"))]));
        args.extend(words(&["--wav", &file(&format!("received{round}"))]));
        args.extend(words(&["--capture", &file(&format!("receiver{round}.pklg"))]));
        let log = stage.out.join(format!("receiver{round}.log"));
        let mut running = stage.programs.start(&Command::new(&stage.options.receiver).args(args), &log)?;
        let port = regex(r"statistics: TCP [\d.]+:(\d+)");
        let ready = || {
            let text = read_text(&log);
            let port = port.captures(&text).filter(|_| text.contains("waiting for BlueCaster"));
            port.map(|c| c[1].parse().ok()).or_else(|| running.ended().map(|_| None))
        };
        match wait_for(START, ready).flatten() {
            Some(port) => Ok(Receiver { running, log, port }),
            None => {
                running.kill();
                Err(format!("the receiver did not start, see {}", log.display()))
            }
        }
    }

    /// As BlueCaster's page for it does
    fn configure(&self, codec: &str) -> Result<(), String> {
        let failed = |e: std::io::Error| format!("the receiver's port: {e}");
        let mut client = BufReader::new(TcpStream::connect(("127.0.0.1", self.port)).map_err(failed)?);
        let mut hello = String::new();
        client.read_line(&mut hello).map_err(failed)?;
        let message = format!("{{\"type\":\"configure\",\"mtu\":{MTU_CONFIGURED},\"codecs\":[\"{codec}\"]}}\n");
        client.get_mut().write_all(message.as_bytes()).map_err(failed)?;
        let done = || read_text(&self.log).contains("new settings from BlueCaster").then_some(());
        wait_for(START, done).ok_or_else(|| "the receiver was not configured".to_string())
    }
}

/// BlueCaster on the virtual adapter at `port` streams to the receiver
pub(crate) fn stream(
    stage: &Stage,
    case: ReceiverCase,
    round: &str,
    adapter: &[String],
    port: u16,
) -> Result<Outcome, String> {
    let mut receiver = Receiver::start(stage, case, round, adapter)?;
    if case.how == How::Configured {
        receiver.configure(case.said)?;
    }
    let host = if case.how == How::Found { "auto" } else { "127.0.0.1" };
    let (duration, target) = (stage.options.duration.to_string(), format!("{host}:{}", receiver.port));
    let mut args = words(&["--cli", "--hci-tcp", &format!("127.0.0.1:{port}"), "--remote-sink", &target]);
    args.extend(words(&["-c", case.codec, "--test-tone", "--duration", &duration]));
    let name = format!("bluecaster{round}");
    let limit = Duration::from_secs(u64::from(stage.options.duration) + 90);
    let exit = stage.core(&name, &stage.out.join("config"), &args, &[])?.finish(limit);
    // It says what the whole stream was as soon as the link is down
    let over = || read_text(&receiver.log).contains("disconnected: ").then_some(());
    wait_for(Duration::from_secs(10), over);
    let still_ran = receiver.running.ended().is_none();
    receiver.running.stop();

    let mut outcome = Outcome::default();
    if !exit.ok() {
        outcome.failures.push(format!("BlueCaster exited with {exit} (see {name}.log)"));
    }
    if !still_ran {
        outcome.failures.push("the receiver ended early".into());
    } else if cfg!(unix) && receiver.running.ended() != Some(Exit::Code(Some(0))) {
        outcome.failures.push("the receiver did not end well".into());
    }
    let (sent, received) = (read_text(&stage.out.join(format!("{name}.log"))), read_text(&receiver.log));
    judge(case, &sent, &received, &mut outcome);
    hear(stage, case, round, &received, &mut outcome);
    Ok(outcome)
}

fn numbers<const N: usize>(pattern: &Regex, text: &str) -> Option<[u64; N]> {
    let found = pattern.captures_iter(text).last()?;
    let mut numbers = [0; N];
    for (i, number) in numbers.iter_mut().enumerate() {
        *number = found[i + 1].parse().ok()?;
    }
    Some(numbers)
}

/// What BlueCaster sent, what the receiver counted, and what BlueCaster read
/// from it must be the same
fn judge(case: ReceiverCase, sent: &str, received: &str, outcome: &mut Outcome) {
    let failures = &mut outcome.failures;
    let mut check = |ok: bool, failure: String| {
        if !ok {
            failures.push(failure);
        }
    };
    let packets = numbers::<1>(&regex(r"Sent (\d+) media packets"), sent);
    let own = numbers::<3>(&regex(r"  (\d+) packets, [\d.]+ s of audio, lost (\d+), late (\d+),"), received);
    let read = regex(&format!(
        r"(?m)^Receiver: {} (\d+) packets \([\d.]+ s\), lost (\d+) \([\d.]+%\), late (\d+), .* errors (\d+)",
        regex::escape(case.said)
    ));
    let read = numbers::<4>(&read, sent);
    let (Some([packets]), Some(own), Some([count, lost, late, errors])) = (packets, own, read) else {
        return check(false, format!("numbers are missing: sent {packets:?}, counted {own:?}, read {read:?}"));
    };
    check(packets > 0 && own == [packets, 0, 0], format!("the receiver counted {own:?} of {packets} packets"));
    check(own == [count, lost, late], format!("the receiver counted {own:?}, BlueCaster read {count}, {lost}, {late}"));
    check(errors == 0, format!("{errors} errors"));
    // Everything it finds wrong but the timing, which a busy PC changes
    let wrong: Vec<&str> = received
        .lines()
        .filter_map(|l| l.split_once("   - "))
        .map(|(_, what)| what)
        .filter(|what| !what.starts_with("playout: ") && !what.starts_with("source paused"))
        .collect();
    check(wrong.is_empty(), format!("the receiver found: {}", wrong.join("; ")));
    check(sent.contains(&format!("Bluetooth {SINK_ADDRESS}")), "BlueCaster did not find the receiver".into());
    check(sent.contains(", RSSI "), "no RSSI".into());
    check(!sent.contains("panicked") && !received.contains("panicked"), "a panic".into());
    if case.how == How::Configured {
        let configured = regex(r"new settings from BlueCaster .*: L2CAP MTU 800; codecs ");
        check(configured.is_match(received), "the receiver took other settings".into());
        check(sent.contains(&format!("L2CAP MTU {MTU_CONFIGURED}")), "BlueCaster read another MTU".into());
    }
    outcome.detail = format!("{}: {packets} packets", case.said);
}

/// The audio, if this PC has a decoder for it
fn hear(stage: &Stage, case: ReceiverCase, round: &str, received: &str, outcome: &mut Outcome) {
    let decoded = received.contains(&format!("{} decoded", case.said));
    if !decoded {
        outcome.detail += " | not decoded here";
        return;
    }
    let id = case.said.to_lowercase().replace(' ', "");
    let file = stage.out.join(format!("received{round}_1_{id}.wav"));
    let (ok, notes) = wav::read(&file).map_or_else(|e| (false, e), |s| tone::check_stream(&s, &TEST_TONE, END_GAP_S));
    outcome.detail += &format!(" | {notes}");
    if !ok {
        outcome.failures.push(format!("tone: {notes}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CASE: ReceiverCase = ReceiverCase { codec: "sbc", said: "SBC", how: How::Asked };
    const SENT: &str = "Receiver: pc (127.0.0.1:5), Bluetooth 00:A2:D0:00:00:02 \"x\", L2CAP MTU 1005\n\
                        Sent 10 media packets (9 bytes), 0 dropped\n\
                        Receiver: SBC 10 packets (0.1 s), lost 0 (0.00%), late 0, jitter 1.0 ms, max gap 9 ms, \
                        dropouts 1 (2 ms), skips 0 (0 ms), errors 0, RSSI +0 dB vs. golden range\n";
    const RECEIVED: &str = "12:00:00   10 packets, 0.1 s of audio, lost 0, late 0, max gap 9 ms\n\
                            12:00:00   - playout: buffer ran dry (audible dropout): 1\n";

    fn failures(sent: &str, received: &str) -> usize {
        let mut outcome = Outcome::default();
        judge(CASE, sent, received, &mut outcome);
        outcome.failures.len()
    }

    #[test]
    fn both_sides_must_agree() {
        assert_eq!(failures(SENT, RECEIVED), 0);
        assert_eq!(failures(&SENT.replace("SBC 10", "SBC 9"), RECEIVED), 1);
        assert_eq!(failures(&SENT.replace("Sent 10", "Sent 11"), RECEIVED), 1);
        assert_eq!(failures(&SENT.replace("errors 0", "errors 2"), RECEIVED), 1);
        assert_eq!(failures(SENT, &RECEIVED.replace("playout: buffer", "SBC: decode error")), 1);
        assert_eq!(failures(SENT, ""), 1);
    }
}
