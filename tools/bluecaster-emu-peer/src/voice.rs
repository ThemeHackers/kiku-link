//! The voice link: a tone goes out as over a microphone, and what comes in is
//! kept until a command asks which tone it is. There is no Hands-Free
//! Profile around it.

use std::collections::VecDeque;
use std::f64::consts::TAU;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use bluecaster_emu_host::runtime::Runtime;
use bluecaster_emu_host::{Host, Link, Reply, Voice};
use serde_json::{Value, json};

use crate::arguments::Arguments;
use crate::commands::{Commands, Outcome};
use crate::peer::Peer;

/// Samples a second, 16 bits each: the controllers carry them as CVSD
const RATE: usize = 8000;
/// Bytes in a packet to the controller, and the time between two of them
const PACKET: usize = 60;
const PERIOD: Duration = Duration::from_micros(3750);
/// What is judged together: 20 ms have whole periods of every tone allowed
const BLOCK: usize = RATE / 50;
/// The latest sound that is kept
const MOST: usize = 20 * RATE;
/// Another device has no buffer or no time for it (Core Vol 1 Part F)
const LIMITED_RESOURCES: u8 = 0x0D;

/// The voice link that is up
struct Call {
    handle: u16,
    address: String,
    /// Samples sent so far
    position: usize,
    sent: u64,
    /// Packets put off because the controller had no free buffer
    waits: u64,
    received: u64,
    /// Received, but marked as damaged or missing
    bad: u64,
    samples: VecDeque<i16>,
    /// All samples received, kept or not
    heard: usize,
}

#[derive(Default)]
pub struct VoiceLink {
    /// Takes voice links others open
    takes: bool,
    /// Of the tone it sends
    hz: f64,
    call: Option<Call>,
    /// Voice links to send on; `main` has a thread for them
    speaker: Option<std::sync::mpsc::Sender<u16>>,
}

/// Sends on the voice links whose handles come in, each until it is down
pub fn speak(runtime: &Runtime<Peer>, links: Receiver<u16>) {
    for handle in links {
        let mut next = Instant::now();
        while runtime.with(|peer, host| peer.voice.send(host, handle)) {
            next += PERIOD;
            std::thread::sleep(next.saturating_duration_since(Instant::now()));
        }
    }
}

impl VoiceLink {
    pub fn new(speaker: std::sync::mpsc::Sender<u16>) -> VoiceLink {
        VoiceLink { speaker: Some(speaker), ..VoiceLink::default() }
    }

    /// Sends one packet; false: the voice link is down
    fn send(&mut self, host: &mut Host, handle: u16) -> bool {
        let Some(call) = self.call.as_mut().filter(|c| c.handle == handle) else { return false };
        if host.takes_more_voice() {
            host.send_voice(handle, &tone(self.hz, call.position));
            call.position += PACKET / 2;
            call.sent += 1;
        } else {
            call.waits += 1;
        }
        true
    }

    /// Another device asks for a voice link: whether it was taken
    pub fn asked(&self, host: &mut Host, link: &Link) -> bool {
        let takes = self.takes && self.call.is_none();
        if takes {
            host.accept_voice(link.address, Voice::Cvsd);
        } else {
            host.reject_voice(link.address, LIMITED_RESOURCES);
        }
        takes
    }

    pub fn up(&mut self, link: &Link, handle: u16) {
        self.call = Some(Call {
            handle,
            address: link.address.to_string(),
            position: 0,
            sent: 0,
            waits: 0,
            received: 0,
            bad: 0,
            samples: VecDeque::new(),
            heard: 0,
        });
        if let Some(speaker) = &self.speaker {
            let _ = speaker.send(handle);
        }
    }

    /// The address it went to, if it was up
    pub fn down(&mut self, handle: u16) -> Option<String> {
        self.call.take_if(|c| c.handle == handle).map(|c| c.address)
    }

    pub fn data(&mut self, handle: u16, status: u8, data: &[u8]) {
        let Some(call) = self.call.as_mut().filter(|c| c.handle == handle) else { return };
        call.received += 1;
        call.bad += u64::from(status != 0);
        let samples = data.as_chunks().0;
        call.heard += samples.len();
        call.samples.extend(samples.iter().map(|s| i16::from_le_bytes(*s)));
        let old = call.samples.len().saturating_sub(MOST);
        call.samples.drain(..old);
    }

    pub fn json(&self) -> Value {
        self.call.as_ref().map_or(Value::Null, |c| c.address.clone().into())
    }
}

/// A packet of a tone from this sample on
fn tone(hz: f64, from: usize) -> Vec<u8> {
    const AMPLITUDE: f64 = 8000.0;
    let sample = |i: usize| AMPLITUDE * (TAU * hz * i as f64 / RATE as f64).sin();
    (from..from + PACKET / 2).flat_map(|i| (sample(i) as i16).to_le_bytes()).collect()
}

/// The share of the energy at one frequency, by Goertzel's algorithm: 1 is a
/// pure tone
fn share(samples: &[i16], hz: f64) -> f64 {
    let k = 2.0 * (TAU * hz / RATE as f64).cos();
    let (mut s1, mut s2, mut total) = (0.0, 0.0, 0.0);
    for x in samples.iter().copied().map(f64::from) {
        (s1, s2) = (x + k * s1 - s2, s1);
        total += x * x;
    }
    let power = s1 * s1 + s2 * s2 - k * s1 * s2;
    if total == 0.0 { 0.0 } else { 2.0 * power / samples.len() as f64 / total }
}

/// How many blocks there are, how many of them are this tone, and its mean
/// share
fn judge(samples: &[i16], hz: f64) -> (usize, usize, f64) {
    let shares: Vec<f64> = samples.as_chunks::<BLOCK>().0.iter().map(|block| share(block, hz)).collect();
    let good = shares.iter().filter(|s| **s > 0.9).count();
    (shares.len(), good, shares.iter().sum::<f64>() / shares.len().max(1) as f64)
}

/// A tone with whole periods in a block
fn frequency(hz: Option<usize>, default: usize) -> Result<f64, String> {
    let hz = hz.unwrap_or(default);
    let fits = (100..RATE / 2).contains(&hz) && hz.is_multiple_of(50);
    if fits { Ok(hz as f64) } else { Err("tone must be a multiple of 50 from 100 to 3950 (Hz)".into()) }
}

impl Commands {
    pub fn voice_take(&self, mut a: Arguments) -> Outcome {
        let on = a.flag("on")?.unwrap_or(true);
        let hz = frequency(a.count("tone")?, 1000)?;
        a.end()?;
        self.runtime.with(|peer, host| {
            host.take_voice();
            peer.voice.takes = on;
            peer.voice.hz = hz;
        });
        Ok(json!({"on": on}))
    }

    /// Over the link there is, or over a new one that is paired first
    pub fn voice_open(&self, mut a: Arguments) -> Outcome {
        let address = a.text("address")?;
        let hz = frequency(a.count("tone")?, 1000)?;
        let timeout = a.seconds("connect_timeout")?.unwrap_or(Duration::from_secs(20));
        a.end()?;
        let (link, _) = self.connect_classic(address.as_deref(), timeout)?;
        self.secure(link).map_err(|e| format!("pairing failed ({e})"))?;
        let ticket = self.runtime.with(|peer, host| {
            if peer.voice.call.is_some() {
                return Err("a voice link is up".to_string());
            }
            peer.voice.hz = hz;
            Ok(host.open_voice(link, Voice::Cvsd))
        })?;
        match self.runtime.wait(ticket, Duration::from_secs(10)) {
            Ok(Reply::Link(_)) => Ok(json!({})),
            Ok(_) => Err("no voice link".into()),
            Err(e) => Err(format!("no voice link ({e})")),
        }
    }

    pub fn voice_close(&self, a: Arguments) -> Outcome {
        a.end()?;
        let handle = self.runtime.with(|peer, host| {
            let handle = peer.voice.call.as_ref().map(|c| c.handle);
            handle.inspect(|h| host.end_voice(*h))
        });
        let handle = handle.ok_or("no voice link is up")?;
        let is_down = |peer: &mut Peer, _: &mut Host| {
            peer.voice.call.as_ref().is_none_or(|c| c.handle != handle).then_some(json!({}))
        };
        self.runtime.wait_until(Duration::from_secs(5), is_down).ok_or("the voice link did not end".into())
    }

    /// Judges the sound of the seconds from now on
    pub fn voice_listen(&self, mut a: Arguments) -> Outcome {
        let hz = frequency(a.count("tone")?, 1000)?;
        let seconds = a.seconds("seconds")?.unwrap_or(Duration::from_secs(3));
        a.end()?;
        let wanted = (seconds.as_secs_f64() * RATE as f64) as usize / BLOCK * BLOCK;
        if !(BLOCK..=MOST).contains(&wanted) {
            return Err("seconds must be from 0.02 to 20".into());
        }
        let counts = |c: &Call| (c.handle, c.heard, [c.received, c.bad, c.sent, c.waits]);
        let before = self.runtime.with(|peer, _| peer.voice.call.as_ref().map(counts));
        let (handle, start, before) = before.ok_or("no voice link is up")?;
        let began = Instant::now();
        // None: it ended meanwhile
        let done = self.runtime.wait_until(seconds + Duration::from_secs(5), |peer, _| {
            let Some(call) = peer.voice.call.as_ref().filter(|c| c.handle == handle) else { return Some(None) };
            let over = call.heard.checked_sub(start + wanted)?;
            let end = call.samples.len() - over.min(call.samples.len());
            let samples: Vec<i16> = call.samples.iter().take(end).copied().collect();
            Some(Some((samples[end.saturating_sub(wanted)..].to_vec(), counts(call).2)))
        });
        let took = began.elapsed().as_secs_f64();
        let (samples, after) = match done {
            Some(Some(done)) => done,
            Some(None) => return Err("the voice link ended".into()),
            None => return Err(format!("less than {} s of sound came in", seconds.as_secs_f64())),
        };
        let (blocks, good, mean) = judge(&samples, hz);
        let [received, bad, sent, waits] = std::array::from_fn(|i| after[i] - before[i]);
        Ok(json!({
            // As the emulated headset judges its own
            "tone_ok": good * 10 >= blocks * 9,
            "blocks": blocks, "good_blocks": good, "share": (mean * 1000.0).round() / 1000.0,
            "received": received, "bad": bad, "sent": sent, "waits": waits, "seconds": (took * 100.0).round() / 100.0,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sound(hz: f64, packets: usize) -> Vec<i16> {
        let bytes: Vec<u8> = (0..packets).flat_map(|i| tone(hz, i * PACKET / 2)).collect();
        bytes.as_chunks().0.iter().map(|s| i16::from_le_bytes(*s)).collect()
    }

    #[test]
    fn a_tone_is_told_from_others() {
        for hz in [100.0, 1000.0, 1250.0, 3950.0] {
            let (blocks, good, share) = judge(&sound(hz, 160), hz);
            assert!((blocks, good) == (30, 30) && share > 0.99, "{hz}: {good} of {blocks}, {share}");
            assert_eq!(judge(&sound(hz, 160), 1500.0).1, 0, "{hz}");
        }
        assert_eq!(judge(&[0; BLOCK], 1000.0), (1, 0, 0.0));
        assert_eq!(judge(&[], 1000.0), (0, 0, 0.0));
        // A missing packet spoils its block
        let mut broken = sound(1000.0, 160);
        broken.drain(1000..1030);
        let (blocks, good, _) = judge(&broken, 1000.0);
        assert!(blocks == 29 && good < blocks, "{good} of {blocks}");
    }

    #[test]
    fn only_tones_with_whole_periods_are_taken() {
        assert_eq!(frequency(None, 1000), Ok(1000.0));
        assert_eq!(frequency(Some(1250), 1000), Ok(1250.0));
        for wrong in [0, 50, 1010, 4000] {
            assert!(frequency(Some(wrong), 1000).is_err(), "{wrong}");
        }
    }
}
