//! The tool on a second adapter, which the core leaves to a process of its
//! own, beside a stream to the headphones on the first one.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::devices::{Devices, Phone, record};
use super::{PHONE_DELAY_S, judge, sbc_stream, start_core_with, to_headphones, words};
use crate::case::Heard;
use crate::ipc::Client;
use crate::peer::cases::write;
use crate::process::{Running, kill, wait_for};
use crate::stage::{Outcome, SocketFolder, Stage};
use crate::{checks, pklg, read_text, regex};

/// How long its process may take to end
const CHILD_ENDS: Duration = Duration::from_secs(8);
/// How long the samples of the diagnostics are read: less than the phone plays
const DIAGNOSTICS: Duration = Duration::from_secs(5);

/// The tool runs, in the process with this number
pub const STARTED: &str = r"(?m)^sink: on, discoverable, second adapter process (\d+)\r?$";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    /// The phone plays to it
    Plays,
    /// Started and stopped three times
    Cycles,
    /// Its process is killed: the stream to the headphones goes on
    ChildKilled,
    /// The core is killed: its process ends, too
    CoreKilled,
    /// The headphones play what the phone sends to it
    Relay,
    /// The samples of the diagnostics tell of the phone's stream
    Diagnostics,
    /// The same with the tool on the headphones' adapter
    DiagnosticsOnFirst,
}

struct Scene<'a> {
    stage: &'a Stage<'a>,
    core: Running,
    instance: String,
    sockets: SocketFolder,
}

impl Scene<'_> {
    fn log(&self) -> String {
        read_text(&self.stage.out.join("bluecaster.log"))
    }

    fn says(&self, pattern: &str, limit: Duration) -> bool {
        let pattern = regex(pattern);
        wait_for(limit, || pattern.is_match(&self.log()).then_some(())).is_some()
    }

    fn client(&mut self) -> Result<Client, String> {
        let core = &mut self.core;
        let ended = std::cell::RefCell::new(core);
        let over = || ended.borrow_mut().ended().is_some();
        Client::connect(&self.instance, &self.sockets.socket, "emu-sink/1", over)
    }

    /// The cores beside the first one: those it started
    fn children(&self) -> Vec<String> {
        let own = format!("(process {})", self.core.id());
        let core = |line: &String| line.contains("bluecaster-core") && !line.contains(&own);
        self.stage.programs.running().into_iter().filter(core).collect()
    }

    /// The same once there are `count` of them, or after a while
    fn settled(&self, count: usize, limit: Duration) -> Vec<String> {
        wait_for(limit, || Some(self.children()).filter(|c| c.len() == count)).unwrap_or_else(|| self.children())
    }

    /// The process that the log names, which has to be the only one
    fn child(&self) -> Result<u32, String> {
        let line = regex(STARTED);
        let found = wait_for(Duration::from_secs(40), || line.captures(&self.log())?[1].parse().ok());
        let id: u32 = found.ok_or("the tool did not start on the second adapter")?;
        let children = self.children();
        match &children[..] {
            [one] if one.contains(&format!("(process {id})")) => Ok(id),
            _ => Err(format!("the core started {children:?}, and says process {id}")),
        }
    }
}

pub fn run(stage: &Stage, what: What) -> Result<Outcome, String> {
    let second = what != What::DiagnosticsOnFirst;
    let diagnostics = matches!(what, What::Diagnostics | What::DiagnosticsOnFirst);
    let stream = match what {
        What::Cycles | What::CoreKilled => None,
        _ => Some(record(stage, "aac", stage.options.duration)?),
    };
    let phone = stream.clone().map(|s| Phone { delay_s: PHONE_DELAY_S, ..Phone::plays(&[s]) });
    let mut around = Devices::with_headphones(phone);
    around.second_adapter = second;
    let mut devices = Devices::start(stage, &around)?;
    let duration = match (&stream, what) {
        (Some(s), _) => (PHONE_DELAY_S + s.seconds + 4.0) as u32 + if diagnostics { 5 } else { 0 },
        (None, What::Cycles) => 30,
        (None, _) => 20,
    };
    let mut args = to_headphones(&devices, duration);
    if second {
        args.extend(["--sink-hci-tcp".to_string(), devices.second_port()]);
    }
    if what != What::Cycles {
        args.extend(words(&["--a2dp-sink", "--sink-output", "{out}/sink-out.wav"]));
    }
    if what == What::Relay {
        args.extend(words(&["-m", "bluetooth"]));
    }
    if matches!(what, What::Cycles | What::ChildKilled) || diagnostics {
        args.push("--ipc".into());
    }
    // A client may start the tool only with these
    let settings = json!({"debug_mode": true, "dev_features": {"a2dp_sink": true}});
    write(&stage.out.join("config/settings.json"), &settings.to_string())?;
    let instance = format!("emu-sink-{}", devices.number());
    let sockets = SocketFolder::new(&instance, &stage.out.join("config"))?;
    let runtime = sockets.runtime();
    let env = [("BLUECASTER_INSTANCE", instance.as_str()), ("XDG_RUNTIME_DIR", runtime.as_str())];
    let core = start_core_with(stage, "bluecaster", sockets.settings(), &args, &env)?;
    let mut scene = Scene { stage, core, instance: instance.clone(), sockets };
    let mut outcome = Outcome::default();
    let mut notes = Vec::new();
    let done = match what {
        What::Plays | What::Relay => scene.child().map(|_| ()),
        What::Cycles => cycles(&mut scene, &mut notes, &mut outcome.failures),
        What::ChildKilled => child_killed(&mut scene, &mut notes, &mut outcome.failures),
        What::CoreKilled => core_killed(&mut scene, &mut notes),
        What::Diagnostics => scene.child().and_then(|_| samples(&mut scene, false, &mut notes, &mut outcome.failures)),
        What::DiagnosticsOnFirst => samples(&mut scene, true, &mut notes, &mut outcome.failures),
    };
    outcome.failures.extend(done.err());
    if what == What::CoreKilled {
        devices.stop();
        outcome.detail = notes.join("; ");
        return Ok(outcome);
    }
    judge::exited(scene.core.finish(Duration::from_secs(u64::from(duration) + 90)), &mut outcome);
    let left = scene.settled(0, CHILD_ENDS);
    if !left.is_empty() {
        outcome.failures.push(format!("still running after the core ended: {left:?}"));
    }
    devices.stop();

    let mut headphones = Outcome::default();
    let heard = match &stream {
        Some(stream) if what == What::Relay => Heard::While(stream.seconds),
        _ => Heard::Throughout,
    };
    checks::received(stage, &sbc_stream(48000, duration, heard), "received", "sink.pklg", &mut headphones);
    judge::add(&mut outcome, "headset", headphones);
    let (log, phone) = (scene.log(), read_text(&stage.out.join("phone.log")));
    if !matches!(what, What::Cycles | What::DiagnosticsOnFirst) && !log.contains("A2DP sink: on, on the second adapter")
    {
        outcome.failures.push("the tool did not start on the second adapter".into());
    }
    if what == What::DiagnosticsOnFirst {
        let links = links_read(&std::fs::read(stage.out.join("bluecaster.pklg")).unwrap_or_default());
        notes.push(format!("radio readings of {links} links"));
        if links < 2 {
            let expected = "expected the headphones' and the phone's";
            outcome.failures.push(format!("radio readings of {links} link(s), {expected}"));
        }
    }
    if let Some(stream) = stream.filter(|_| what != What::ChildKilled) {
        let mut tool = Outcome::default();
        let judge = if what == What::Relay { judge::relay } else { judge::tool };
        judge(&stage.out, &log, &phone, "AAC, ", stream.packets, &mut tool);
        judge::add(&mut outcome, "phone", tool);
    }
    outcome.detail = [notes.join("; "), outcome.detail].join(" || ").trim_start_matches(" || ").to_string();
    Ok(outcome)
}

fn cycles(scene: &mut Scene, notes: &mut Vec<String>, failures: &mut Vec<String>) -> Result<(), String> {
    if !scene.says(r"\[Streaming\]", Duration::from_secs(40)) {
        return Err("the core never streamed to the headphones".into());
    }
    let mut client = scene.client()?;
    let mut seen = Vec::new();
    for i in 1..=3 {
        let started = client.request("sink.start", json!({"output": "", "adapter": "second"}))?;
        match started {
            Ok(answer) if !answer["adapter"].is_null() => {}
            Ok(answer) => return Err(format!("start {i}: {answer}")),
            Err(refusal) => return Err(format!("start {i}: {refusal}")),
        }
        let children = scene.settled(1, Duration::from_secs(5));
        if children.len() != 1 {
            failures.push(format!("start {i}: {} processes of the second adapter", children.len()));
        }
        seen.extend(children);
        std::thread::sleep(Duration::from_secs(2));
        let on = |client: &mut Client| client.request("sink.status", Value::Null).map(|s| s.is_ok_and(|s| is_on(&s)));
        if !on(&mut client)? {
            failures.push(format!("start {i}: sink.status says off"));
        }
        if let Err(refusal) = client.request("sink.stop", Value::Null)? {
            failures.push(format!("stop {i}: {refusal}"));
        }
        let stopped = Instant::now();
        let left = scene.settled(0, CHILD_ENDS);
        if !left.is_empty() {
            failures.push(format!("stop {i}: {left:?} left"));
        }
        if on(&mut client)? {
            failures.push(format!("stop {i}: sink.status says on"));
        }
        notes.push(format!("cycle {i}: ended in {:.1} s", stopped.elapsed().as_secs_f64()));
        std::thread::sleep(Duration::from_secs(1));
    }
    let count = seen.len();
    seen.sort();
    seen.dedup();
    if seen.len() != count {
        failures.push(format!("the same process for two starts: {seen:?}"));
    }
    Ok(())
}

/// The status of a tool that is off is empty
fn is_on(status: &Value) -> bool {
    status.as_object().is_some_and(|s| !s.is_empty())
}

fn child_killed(scene: &mut Scene, notes: &mut Vec<String>, failures: &mut Vec<String>) -> Result<(), String> {
    let child = scene.child()?;
    if !scene.says("A2DP sink: decoding ", Duration::from_secs(40)) {
        return Err("the tool decoded nothing before its process was killed".into());
    }
    std::thread::sleep(Duration::from_secs(2));
    kill(child).map_err(|e| format!("the second adapter's process: {e}"))?;
    let killed = Instant::now();
    let mut client = scene.client()?;
    let off = wait_for(Duration::from_secs(10), || match client.request("sink.status", Value::Null) {
        Ok(Ok(status)) if is_on(&status) => None,
        other => Some(other),
    });
    off.ok_or("sink.status still says on 10 s after the process was killed")??.map_err(|e| e.to_string())?;
    notes.push(format!("tool off {:.1} s after the kill", killed.elapsed().as_secs_f64()));
    if !scene.says("A2DP sink: decoding ended", Duration::from_secs(5)) {
        failures.push("no \"decoding ended\" line after the kill".into());
    }
    Ok(())
}

fn core_killed(scene: &mut Scene, notes: &mut Vec<String>) -> Result<(), String> {
    scene.child()?;
    std::thread::sleep(Duration::from_secs(3));
    scene.core.kill();
    let killed = Instant::now();
    let left = scene.settled(0, CHILD_ENDS);
    if !left.is_empty() {
        return Err(format!("still running {} s after the core was killed: {left:?}", CHILD_ENDS.as_secs()));
    }
    notes.push(format!("second adapter process ended {:.1} s after the core", killed.elapsed().as_secs_f64()));
    Ok(())
}

fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    values.get(values.len() / 2).copied().unwrap_or_default()
}

/// Reads the samples while the phone plays. Each has what the tool receives,
/// with the readings of the phone's link; its air time counts for the
/// headphones' adapter only if the tool is on that one
fn samples(
    scene: &mut Scene,
    same_adapter: bool,
    notes: &mut Vec<String>,
    failures: &mut Vec<String>,
) -> Result<(), String> {
    if !scene.says("A2DP sink: decoding ", Duration::from_secs(60)) {
        return Err("the tool decoded nothing".into());
    }
    let mut client = scene.client()?;
    client
        .request("diag.subscribe", json!({"logs": null, "link": true}))?
        .map_err(|e| format!("diag.subscribe: {e}"))?;
    let (end, mut samples) = (Instant::now() + DIAGNOSTICS, Vec::new());
    while let Some(sample) = client.event("link", end.saturating_duration_since(Instant::now()), |_| true)? {
        samples.push(sample);
    }
    let text = serde_json::to_string_pretty(&samples).map_err(|e| e.to_string())?;
    write(&scene.stage.out.join("link_samples.json"), &text)?;
    judge_samples(&samples, same_adapter, notes, failures);
    Ok(())
}

fn judge_samples(samples: &[Value], same_adapter: bool, notes: &mut Vec<String>, failures: &mut Vec<String>) {
    let count = samples.len();
    let seconds = DIAGNOSTICS.as_secs();
    // There are four a second
    if (count as u64) < 2 * seconds {
        failures.push(format!("{count} link samples in {seconds} s"));
    }
    let received: Vec<&Value> = samples.iter().map(|s| &s["sink"]).filter(|s| s.is_object()).collect();
    notes.push(format!("{count} link samples, {} with the reception", received.len()));
    if received.len() != count {
        failures.push(format!("{} link samples without the reception", count - received.len()));
    }
    let Some(last) = received.last() else { return };
    let number = |of: &Value, key: &str| of[key].as_f64().unwrap_or_default();
    let moving: Vec<&&Value> = received.iter().filter(|s| number(s, "packets_per_second") > 0.0).collect();
    if moving.is_empty() || moving.len() < received.len() / 2 {
        failures.push(format!("packets arrive in {} of {} samples", moving.len(), received.len()));
    } else {
        let kbps = median(moving.iter().map(|s| number(s, "bytes_per_second") * 8.0 / 1000.0).collect());
        let packets = median(moving.iter().map(|s| number(s, "packets_per_second")).collect());
        notes.push(format!("reception: median {kbps:.0} kbps, {packets:.1} packets/s"));
        if !(100.0..=400.0).contains(&kbps) {
            failures.push(format!("received bit rate {kbps:.0} kbps (AAC has about 256)"));
        }
    }
    if received.iter().any(|s| s["same_adapter"] != same_adapter) {
        failures.push(format!("same_adapter is not {same_adapter}"));
    }
    let (packets, lost, errors) = (number(last, "packets"), number(last, "lost"), number(last, "errors"));
    if packets <= 0.0 || lost > 0.0 || errors > 0.0 {
        failures.push(format!("counters: {packets} packets, {lost} lost, {errors} errors"));
    }
    let air: Vec<f64> = moving.iter().filter_map(|s| s["airtime"].as_f64()).collect();
    if air.len() != moving.len() {
        failures.push(format!("air time in {} of {} samples with packets", air.len(), moving.len()));
    }
    notes.extend(air.last().map(|a| format!("air time {:.1} %", a * 100.0)));
    for (key, what) in [("rssi", "RSSI"), ("afh_in_use", "AFH reading")] {
        let of_phone = received.iter().filter(|s| !s[key].is_null()).count();
        let of_headphones = samples.iter().filter(|s| !s[key].is_null()).count();
        notes.push(format!("{what}: {of_phone} of the phone's link, {of_headphones} of the headphones'"));
        if of_headphones > 0 && of_phone == 0 {
            failures.push(format!("no {what} of the phone's link, but of the headphones'"));
        }
    }
}

/// How many links BlueCaster asked its adapter for RSSI or the AFH map of
fn links_read(capture: &[u8]) -> usize {
    const READ_RSSI: u16 = 0x1405;
    const READ_AFH_MAP: u16 = 0x1406;
    let link = |record: &pklg::Record| match *record.packet {
        [a, b, _, low, high, ..]
            if record.kind == pklg::COMMAND && [READ_RSSI, READ_AFH_MAP].contains(&u16::from_le_bytes([a, b])) =>
        {
            Some(u16::from_le_bytes([low, high & 0x0F]))
        }
        _ => None,
    };
    let links: std::collections::BTreeSet<u16> = pklg::records(capture).iter().filter_map(link).collect();
    links.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_without_a_reception_that_moves_fail() {
        let sink = json!({"packets_per_second": 46.9, "bytes_per_second": 32000.0, "same_adapter": false,
            "packets": 90, "lost": 0, "errors": 0, "airtime": 0.08, "rssi": -40, "afh_in_use": 79});
        let sample = json!({"rssi": -40, "afh_in_use": 79, "sink": sink});
        let judge = |samples: &[Value], same| {
            let mut failures = Vec::new();
            judge_samples(samples, same, &mut Vec::new(), &mut failures);
            failures
        };
        let good = vec![sample.clone(); 20];
        assert_eq!(judge(&good, false), Vec::<String>::new());
        assert_eq!(judge(&good, true), ["same_adapter is not true"]);
        assert_eq!(judge(&good[..9], false), ["9 link samples in 5 s"]);
        let changed = |key: &str, value: Value| {
            let mut samples = good.clone();
            samples.iter_mut().for_each(|s| s["sink"][key] = value.clone());
            judge(&samples, false)
        };
        assert_eq!(changed("packets_per_second", json!(0)), ["packets arrive in 0 of 20 samples"]);
        assert_eq!(changed("bytes_per_second", json!(9000)), ["received bit rate 72 kbps (AAC has about 256)"]);
        assert_eq!(changed("lost", json!(1)), ["counters: 90 packets, 1 lost, 0 errors"]);
        assert_eq!(changed("airtime", Value::Null), ["air time in 0 of 20 samples with packets"]);
        assert_eq!(changed("rssi", Value::Null), ["no RSSI of the phone's link, but of the headphones'"]);
        let mut without = good.clone();
        without[3]["sink"] = Value::Null;
        assert_eq!(judge(&without, false), ["1 link samples without the reception"]);
        assert!(is_on(&json!({"adapter": "x"})) && !is_on(&Value::Null));
    }

    #[test]
    fn links_are_counted_once() {
        let read = |low: u8| {
            let packet = [0x05, 0x14, 2, low, 0];
            let head = [(packet.len() as u32 + 9).to_be_bytes(), [0; 4], [0; 4]].concat();
            [&head[..], &[pklg::COMMAND], &packet].concat()
        };
        assert_eq!(links_read(&[read(1), read(2), read(1)].concat()), 2);
        assert_eq!(links_read(&read(1)), 1);
    }
}
