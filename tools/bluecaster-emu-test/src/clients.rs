//! What another program does over the core's IPC while a case runs. Each
//! client returns what went wrong.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::json;

use crate::ipc::Client;
use crate::process::wait_for;
use crate::{SINK_ADDRESS, read_text, regex};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Opens the headphones' echo service, is refused the hands-free one, and
    /// loses a channel with the stream
    Rfcomm,
    /// Hears of each press of the headphones' button
    Buttons,
    /// Turns on noise cancelling, of the modes the log has to offer
    Noise(&'static str),
    /// Another app, which controls Sony's headphones itself
    OtherApp,
    /// Sets equalizer and multipoint
    Equalizer,
    /// Turns on low latency for the LE Audio link of Sony's earbuds
    LeQuality,
}

const ECHO: &str = "5D6A7B8C-0E1F-4A2B-9C3D-4E5F60718293";
const SONY: &str = "956C7B26-D49A-4BA8-B03F-B17D393CB6E2";
const OFFERED: Duration = Duration::from_secs(40);
const SHOWN: Duration = Duration::from_secs(10);

/// The core a client talks to
pub struct Core<'a> {
    pub instance: &'a str,
    /// Its socket; not used on Windows
    pub socket: &'a Path,
    /// The folder of the case, with bluecaster.log
    pub out: &'a Path,
    /// The core has ended
    pub over: &'a AtomicBool,
}

impl Core<'_> {
    /// Whether BlueCaster's log gets a line like this. The core of --cli sends
    /// no events of the stream: the earbuds' state is in its "Buds:" lines
    fn logs(&self, pattern: &str, limit: Duration) -> bool {
        let (pattern, log) = (regex(pattern), self.out.join("bluecaster.log"));
        let found = wait_for(limit, || {
            let over = self.over.load(Ordering::Relaxed);
            let found = pattern.is_match(&read_text(&log));
            (found || over).then_some(found)
        });
        found == Some(true)
    }
}

/// Runs a client to its end
pub fn run(kind: Kind, core: &Core) -> Vec<String> {
    let mut failures = Vec::new();
    let name = match kind {
        Kind::Rfcomm => "emu-rfcomm/1",
        Kind::Buttons => "emu-buttons/1",
        Kind::Noise(_) => "emu-noise/1",
        Kind::OtherApp => "emu-other-app/1",
        Kind::Equalizer => "emu-eq/1",
        Kind::LeQuality => "emu-le-quality/1",
    };
    let connected = Client::connect(core.instance, core.socket, name, || core.over.load(Ordering::Relaxed));
    let mut client = match connected {
        Ok(client) => client,
        Err(e) => return vec![e],
    };
    let result = match kind {
        Kind::Rfcomm => rfcomm(&mut client, &mut failures),
        Kind::Buttons => buttons(&mut client, &mut failures),
        Kind::Noise(offered) => noise(&mut client, core, offered, &mut failures),
        Kind::OtherApp => other_app(&mut client, core, &mut failures),
        Kind::Equalizer => equalizer(&mut client, core, &mut failures),
        Kind::LeQuality => le_quality(&mut client, core, &mut failures),
    };
    failures.extend(result.err());
    if let Err(e) = std::fs::write(core.out.join("client.log"), &client.log) {
        failures.push(format!("client.log: {e}"));
    }
    drop(client);
    if kind == Kind::OtherApp && failures.is_empty() {
        let again = r"the other app has gone[\s\S]*Buds: .*noise control NoiseCancellation of ";
        if !core.logs(again, Duration::from_secs(15)) {
            failures.push("BlueCaster never controlled them again".into());
        }
    }
    failures
}

fn has_feature(client: &Client, feature: &str) -> bool {
    client.welcome["features"].as_array().is_some_and(|f| f.iter().any(|f| f == feature))
}

const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64(bytes: &[u8]) -> String {
    let group = |chunk: &[u8]| {
        let bits = chunk.iter().chain(&[0, 0]).take(3).fold(0, |bits, b| bits << 8 | usize::from(*b));
        let digit = |i: usize| if i <= chunk.len() { DIGITS[bits >> (18 - 6 * i) & 63] as char } else { '=' };
        [digit(0), digit(1), digit(2), digit(3)]
    };
    bytes.chunks(3).flat_map(group).collect()
}

fn from_base64(text: &str) -> Vec<u8> {
    let (mut bits, mut count, mut bytes) = (0_u32, 0, Vec::new());
    for value in text.bytes().filter_map(|c| DIGITS.iter().position(|d| *d == c)) {
        (bits, count) = (bits << 6 | value as u32, count + 6);
        if count >= 8 {
            count -= 8;
            bytes.push((bits >> count) as u8);
        }
    }
    bytes
}

fn rfcomm(c: &mut Client, failures: &mut Vec<String>) -> Result<(), String> {
    if !has_feature(c, "rfcomm") {
        return Err(format!("IPC: no \"rfcomm\" in the features: {}", c.welcome));
    }
    let echo = json!({"address": SINK_ADDRESS, "uuid": ECHO});
    // Refused until the A2DP connection is up; the stream starts right after
    // it, which a check of the log makes sure of
    std::thread::sleep(Duration::from_secs(1));
    let mut failed = None;
    let opened = wait_for(OFFERED, || match c.request("rfcomm.open", echo.clone()) {
        Ok(Err(refusal)) if refusal.code == "rfcomm.not_connected" => {
            failed = Some(refusal.to_string());
            std::thread::sleep(Duration::from_millis(500));
            None
        }
        other => Some(other),
    });
    let opened = opened.ok_or_else(|| format!("rfcomm.open of the echo service: {}", failed.unwrap_or_default()))??;
    let opened = opened.map_err(|e| format!("rfcomm.open of the echo service: {e}"))?;
    let channel = opened["channel_id"].clone();
    let sent = b"BlueCaster echo\n";
    if let Err(e) = c.request("rfcomm.send", json!({"channel_id": channel, "data": base64(sent)}))? {
        failures.push(format!("rfcomm.send: {e}"));
    }
    let mut received = Vec::new();
    while received.len() < sent.len() {
        let Some(data) = c.event("rfcomm_data", SHOWN, |v| v["channel_id"] == channel)? else { break };
        received.extend(from_base64(data["data"].as_str().unwrap_or_default()));
    }
    if received != sent {
        failures.push(format!("echo: sent {} bytes, received {received:02x?}", sent.len()));
    }
    for uuid in ["111E", "0000111f-0000-1000-8000-00805f9b34fb"] {
        let answer = c.request("rfcomm.open", json!({"address": SINK_ADDRESS, "uuid": uuid}))?;
        if !answer.as_ref().is_err_and(|e| e.code == "rfcomm.service_reserved") {
            failures.push(format!("rfcomm.open of {uuid}: {answer:?}, expected rfcomm.service_reserved"));
        }
    }
    if let Err(e) = c.request("rfcomm.close", json!({"channel_id": channel}))? {
        failures.push(format!("rfcomm.close: {e}"));
    }
    let answer = c.request("rfcomm.send", json!({"channel_id": channel, "data": "AA=="}))?;
    if !answer.as_ref().is_err_and(|e| e.code == "rfcomm.no_channel") {
        failures.push(format!("rfcomm.send after the close: {answer:?}, expected rfcomm.no_channel"));
    }
    // Another one closes with the stream at the end
    let opened = c.request("rfcomm.open", echo)?.map_err(|e| format!("second rfcomm.open: {e}"))?;
    let closed = c.event("rfcomm_closed", Duration::from_secs(30), |v| v["channel_id"] == opened["channel_id"])?;
    let closed = closed.ok_or("no rfcomm_closed when the stream stopped")?;
    if !["disconnected", "stopped"].contains(&closed["reason"].as_str().unwrap_or_default()) {
        failures.push(format!("rfcomm_closed with reason {} when the stream stopped", closed["reason"]));
    }
    Ok(())
}

fn buttons(c: &mut Client, failures: &mut Vec<String>) -> Result<(), String> {
    const PRESSES: usize = 3;
    if !has_feature(c, "media_button") {
        failures.push(format!("IPC: no \"media_button\" in the features: {}", c.welcome));
    }
    // Over TCP no adapter is in use
    let adapter = &c.snapshot["state"]["adapter"];
    if adapter.get("active").is_none_or(|a| !a.is_null()) {
        failures.push(format!("IPC: adapter.active should be null over TCP: {adapter}"));
    }
    for i in 0..2 * PRESSES {
        let wanted = json!({"button": "fast_forward", "pressed": i % 2 == 0, "le_audio": false});
        let Some(told) = c.event("media_button", Duration::from_secs(30), |_| true)? else {
            return Err(format!("{i} media_button events, expected {}", 2 * PRESSES));
        };
        if ["button", "pressed", "le_audio"].iter().any(|k| told[k] != wanted[k]) {
            failures.push(format!("media_button event {i}: {told}, expected {wanted}"));
        }
    }
    Ok(())
}

fn noise(c: &mut Client, core: &Core, offered: &str, failures: &mut Vec<String>) -> Result<(), String> {
    if !core.logs(&format!("Buds: .*noise control Off of {offered}"), OFFERED) {
        return Err("no noise control offered".into());
    }
    if let Err(e) = c.request("stream.set_noise_control", json!({"mode": "noise_cancellation"}))? {
        failures.push(format!("stream.set_noise_control: {e}"));
    }
    if !core.logs("Buds: .*noise control NoiseCancellation of ", SHOWN) {
        failures.push("noise cancelling never shown".into());
    }
    Ok(())
}

/// A command of Sony's protocol
fn sony_command(sequence: u8, payload: &[u8]) -> Vec<u8> {
    const COMMAND: u8 = 0x0C;
    let mut body = [&[COMMAND, sequence][..], &(payload.len() as u32).to_be_bytes(), payload].concat();
    body.push(body.iter().fold(0, |sum, b| sum.wrapping_add(*b)));
    let escape = |b: u8| if matches!(b, 0x3C..=0x3E) { vec![0x3D, b & 0xEF] } else { vec![b] };
    [&[0x3E][..], &body.into_iter().flat_map(escape).collect::<Vec<_>>(), &[0x3C]].concat()
}

/// BlueCaster's own channel closes, the mode the app sets is shown read only,
/// and BlueCaster controls them again once the app is gone ([`run`])
fn other_app(c: &mut Client, core: &Core, failures: &mut Vec<String>) -> Result<(), String> {
    if !core.logs("Buds: .*noise control Off of ", OFFERED) {
        return Err("BlueCaster never offered noise control".into());
    }
    let opened = c.request("rfcomm.open", json!({"address": SINK_ADDRESS, "uuid": SONY}))?;
    let channel = opened.map_err(|e| format!("rfcomm.open of the control service: {e}"))?["channel_id"].clone();
    let commands: [&[u8]; 4] = [&[0, 0], &[6, 0], &[0x66, 0x17], &[0x68, 0x17, 1, 1, 0, 0, 0]];
    for (i, payload) in commands.into_iter().enumerate() {
        let data = base64(&sony_command(i as u8 & 1, payload));
        if let Err(e) = c.request("rfcomm.send", json!({"channel_id": channel, "data": data}))? {
            failures.push(format!("rfcomm.send: {e}"));
        }
        std::thread::sleep(Duration::from_millis(400));
    }
    if !core.logs(r"Buds: .*noise control NoiseCancellation.*\(set in another app\)", SHOWN) {
        failures.push("the mode the other app set never showed read only".into());
    }
    if c.request("stream.set_noise_control", json!({"mode": "off"}))?.is_ok() {
        failures.push("stream.set_noise_control taken while the other app controls them".into());
    }
    Ok(())
}

fn equalizer(c: &mut Client, core: &Core, failures: &mut Vec<String>) -> Result<(), String> {
    if !core.logs(r"Buds: .*multipoint on, equalizer preset Off \(7 presets, 10 bands\)", OFFERED) {
        return Err("no equalizer or multipoint offered".into());
    }
    let steps = [
        ("stream.set_eq_preset", json!({"preset": 1}), "equalizer preset Heavy"),
        (
            "stream.set_eq_gains",
            json!({"gains": [-30, -20, -10, 10, 10, 10, 0, 0, -20, -30]}),
            r"equalizer custom -3\.0/-2\.0/-1\.0/\+1\.0/\+1\.0/\+1\.0/\+0\.0/\+0\.0/-2\.0/-3\.0 dB",
        ),
        ("stream.set_multipoint", json!({"on": false}), "multipoint off"),
    ];
    for (method, parameters, shown) in steps {
        if let Err(e) = c.request(method, parameters)? {
            failures.push(format!("{method}: {e}"));
        } else if !core.logs(&format!("Buds: .*{shown}"), SHOWN) {
            failures.push(format!("{method}: never shown ({shown})"));
        }
    }
    Ok(())
}

/// The change ends the link: the mode is read again once the stream is back
fn le_quality(c: &mut Client, core: &Core, failures: &mut Vec<String>) -> Result<(), String> {
    if !core.logs(r"Buds: .*LE Audio quality HighReliability of \[HighReliability, LowLatencyLimitedEq\]", OFFERED) {
        return Err("no connection quality offered".into());
    }
    // Not one of theirs
    let answer = c.request("stream.set_le_quality", json!({"mode": "low_latency"}))?;
    if !answer.as_ref().is_err_and(|e| e.code == "stream.no_le_quality") {
        failures.push(format!("stream.set_le_quality of a mode not offered: {answer:?}"));
    }
    if let Err(e) = c.request("stream.set_le_quality", json!({"mode": "low_latency_limited_eq"}))? {
        failures.push(format!("stream.set_le_quality: {e}"));
    }
    let again = r"LE Audio stream restored[\s\S]*Buds: .*LE Audio quality LowLatencyLimitedEq of ";
    if !core.logs(again, Duration::from_secs(20)) {
        failures.push("low latency never read after the stream was back".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_survives_base64() {
        for (bytes, text) in [(&b""[..], ""), (b"M", "TQ=="), (b"Ma", "TWE="), (b"Man", "TWFu"), (b"\xFF\xFE", "//4=")]
        {
            assert_eq!(base64(bytes), text);
            assert_eq!(from_base64(text), bytes);
        }
    }

    #[test]
    fn sony_commands_are_escaped() {
        assert_eq!(sony_command(0, &[0, 0]), [0x3E, 0x0C, 0, 0, 0, 0, 2, 0, 0, 0x0E, 0x3C]);
        assert_eq!(sony_command(1, &[0x3C])[7..9], [0x3D, 0x2C]);
    }
}
