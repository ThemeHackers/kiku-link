//! What goes over the voice link of the hands-free unit, both ways: its
//! microphone, a tone, and the check of what the PC sends. It decodes
//! nothing: of a codec with frames it follows their headers (HFP 1.9, 5.7.2),
//! and CVSD arrives as samples, for the controller has the codec.

use std::collections::BTreeMap;
use std::f64::consts::TAU;
use std::fmt;
use std::time::Duration;

use crate::description::VoiceCodec;
use crate::speech::Speech;
use crate::voice_frames;

/// Bytes in a packet to the controller; also a frame with its header
pub const PACKET: usize = 60;
/// The samples of CVSD, 16 bits each
const RATE: usize = 8000;
/// The second byte of the H2 header, by the number of the frame; the first
/// one is always 1
const SEQUENCE: [u8; 4] = [0x08, 0x38, 0xC8, 0xF8];
/// BlueCaster's test tone has 1000 Hz on the left and 1500 Hz on the right,
/// and voice carries both as one channel
const TEST_TONE_HZ: [f64; 2] = [1000.0, 1500.0];

/// The hands-free unit's own sound: a tone of 1500 Hz, or speech
#[derive(Debug)]
pub struct Microphone {
    codec: VoiceCodec,
    /// Samples or frames so far
    position: usize,
    speech: Option<Speech>,
}

impl Microphone {
    pub fn new(codec: VoiceCodec) -> Microphone {
        Microphone { codec, position: 0, speech: None }
    }

    /// Somebody speaks in a noisy room. Over CVSD alone: the frames of the
    /// other codecs are ready-made
    pub fn speaking(codec: VoiceCodec) -> Microphone {
        Microphone { speech: (codec == VoiceCodec::Cvsd).then(Speech::default), ..Microphone::new(codec) }
    }

    /// The time between two packets
    pub fn period(&self) -> Duration {
        match self.codec {
            VoiceCodec::Cvsd => Duration::from_micros(3750),
            VoiceCodec::Msbc | VoiceCodec::Lc3Swb => Duration::from_micros(7500),
        }
    }

    pub fn packet(&mut self) -> Vec<u8> {
        const AMPLITUDE: f64 = 8000.0;
        if let Some(speech) = &mut self.speech {
            return speech.take(PACKET / 2).flat_map(i16::to_le_bytes).collect();
        }
        let frames = match self.codec {
            VoiceCodec::Cvsd => {
                let start = self.position;
                self.position += PACKET / 2;
                let sample = |i: usize| AMPLITUDE * (TAU * 1500.0 * i as f64 / RATE as f64).sin();
                return (start..self.position).flat_map(|i| (sample(i) as i16).to_le_bytes()).collect();
            }
            VoiceCodec::Msbc => &voice_frames::MSBC,
            VoiceCodec::Lc3Swb => &voice_frames::LC3_SWB,
        };
        let number = self.position % frames.len();
        self.position += 1;
        let mut packet = vec![0x01, SEQUENCE[number]];
        packet.extend(bytes(frames[number]));
        packet.resize(PACKET, 0);
        packet
    }
}

fn bytes(hex: &str) -> impl Iterator<Item = u8> {
    let digit = |b: u8| char::from(b).to_digit(16).unwrap_or_default() as u8;
    hex.as_bytes().chunks(2).map(move |pair| pair.iter().fold(0, |byte, b| byte << 4 | digit(*b)))
}

/// What came from the PC over all voice links, and what went back
#[derive(Debug, Default)]
pub struct Heard {
    pub codec: VoiceCodec,
    packets: u64,
    bytes: usize,
    /// How many packets came with which status
    statuses: BTreeMap<u8, u64>,
    samples: Vec<i16>,
    frames: Frames,
    pub sent: u64,
    /// The microphone waited for room in the controller
    pub waits: u64,
}

/// Frames with an H2 header
#[derive(Debug, Default)]
struct Frames {
    partial: Vec<u8>,
    last: Option<usize>,
    in_sequence: u64,
    wrong: u64,
}

impl Frames {
    fn add(&mut self, data: &[u8]) {
        self.partial.extend_from_slice(data);
        while self.partial.len() >= PACKET {
            let frame: Vec<u8> = self.partial.drain(..PACKET).collect();
            let number = SEQUENCE.iter().position(|s| frame[..2] == [0x01, *s]);
            if number.is_some_and(|n| self.last.is_none_or(|last| n == (last + 1) % SEQUENCE.len())) {
                self.in_sequence += 1;
            } else if self.in_sequence > 0 {
                // The silence before the encoder runs does not count
                self.wrong += 1;
            }
            self.last = number.or(self.last);
        }
    }

    fn verdict(&self) -> (Verdict, String) {
        const ENOUGH: u64 = 100;
        let ok = self.in_sequence >= ENOUGH && self.wrong <= self.in_sequence / 50;
        (Verdict::of(ok), format!("h2 {} in sequence, {} not", self.in_sequence, self.wrong))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Ok,
    Fail,
    /// There is too little to say
    Pending,
}

impl Verdict {
    fn of(ok: bool) -> Verdict {
        if ok { Verdict::Ok } else { Verdict::Fail }
    }
}

impl fmt::Display for Verdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Verdict::Ok => "ok",
            Verdict::Fail => "FAIL",
            Verdict::Pending => "pending",
        })
    }
}

impl Heard {
    /// Another voice link: a frame of the one before has no end
    pub fn link_up(&mut self) {
        self.frames.partial.clear();
    }

    pub fn add(&mut self, status: u8, data: &[u8]) {
        const MOST: usize = 10 * RATE;
        self.packets += 1;
        self.bytes += data.len();
        *self.statuses.entry(status).or_default() += 1;
        match self.codec {
            VoiceCodec::Cvsd if self.samples.len() < MOST => {
                self.samples.extend(data.as_chunks().0.iter().map(|sample| i16::from_le_bytes(*sample)));
            }
            VoiceCodec::Cvsd => {}
            VoiceCodec::Msbc | VoiceCodec::Lc3Swb => self.frames.add(data),
        }
    }

    fn verdict(&self) -> (Verdict, String) {
        if self.codec == VoiceCodec::Cvsd { tone(&self.samples) } else { self.frames.verdict() }
    }
}

/// The line for the log
impl fmt::Display for Heard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let statuses: Vec<String> = self.statuses.iter().map(|(status, count)| format!("{status}:{count}")).collect();
        let statuses = if statuses.is_empty() { "-".to_string() } else { statuses.join(" ") };
        let (verdict, notes) = self.verdict();
        write!(
            f,
            "HFP rx: {} packets {} bytes codec {} status {statuses} tone {verdict} {notes} | tx: {} packets, {} waits",
            self.packets,
            self.bytes,
            self.codec.name(),
            self.sent,
            self.waits
        )
    }
}

/// Whether the last three seconds are the test tone, and nothing else. Judged
/// in blocks of 20 ms, which both of its tones fill with whole periods.
/// BlueCaster repeats a few samples now and then while its queue settles after
/// the start. That breaks the phase in one block, not the tone: 90 % of the
/// blocks have to be good.
fn tone(samples: &[i16]) -> (Verdict, String) {
    const BLOCK: usize = RATE / 50;
    const START: usize = RATE / 5;
    let samples = samples.get(START..).unwrap_or_default();
    if samples.len() < RATE / 2 {
        return (Verdict::Pending, format!("({} samples)", samples.len()));
    }
    let samples = &samples[samples.len().saturating_sub(3 * RATE)..];
    let shares: Vec<[f64; 2]> =
        samples.as_chunks::<BLOCK>().0.iter().map(|block| TEST_TONE_HZ.map(|hz| share(block, hz))).collect();
    // The left tone alone is good, too
    let good = shares.iter().filter(|[left, right]| *left > 0.4 && left + right > 0.9).count();
    let mean = |i: usize| shares.iter().map(|s| s[i]).sum::<f64>() / shares.len() as f64;
    let verdict = Verdict::of(good * 10 >= shares.len() * 9);
    let [left, right] = TEST_TONE_HZ;
    let notes =
        format!("{left} Hz ratio {:.3} (+{right} Hz {:.3}) in {good}/{} blocks", mean(0), mean(1), shares.len());
    (verdict, notes)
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

#[cfg(test)]
mod tests {
    use super::*;

    const CODECS: [VoiceCodec; 3] = [VoiceCodec::Cvsd, VoiceCodec::Msbc, VoiceCodec::Lc3Swb];

    fn heard(codec: VoiceCodec) -> Heard {
        Heard { codec, ..Heard::default() }
    }

    fn tones(tones: &[(f64, f64)], count: usize) -> Vec<u8> {
        let sample = |i: usize| tones.iter().map(|(hz, a)| a * (TAU * hz * i as f64 / RATE as f64).sin()).sum::<f64>();
        (0..count).flat_map(|i| (sample(i) as i16).to_le_bytes()).collect()
    }

    #[test]
    fn the_microphone_never_stops_in_the_middle_of_a_period() {
        let mut microphone = Microphone::new(VoiceCodec::Cvsd);
        let sent: Vec<u8> = (0..100).flat_map(|_| microphone.packet()).collect();
        assert_eq!(sent, tones(&[(1500.0, 8000.0)], 100 * PACKET / 2));
        for codec in CODECS {
            let microphone = Microphone::new(codec);
            let bytes = PACKET as f64 / microphone.period().as_secs_f64();
            assert_eq!(bytes.round(), if codec == VoiceCodec::Cvsd { 16000.0 } else { 8000.0 });
        }
    }

    #[test]
    fn frames_have_their_headers_and_arrive_in_pieces() {
        for codec in [VoiceCodec::Msbc, VoiceCodec::Lc3Swb] {
            let mut microphone = Microphone::new(codec);
            let first = microphone.packet();
            // The sync word of mSBC (HFP 1.9, Appendix A)
            assert_eq!((first.len(), first[0], first[1]), (PACKET, 1, 0x08));
            assert_eq!(first[2] == 0xAD, codec == VoiceCodec::Msbc);
            let mut heard = heard(codec);
            heard.link_up();
            // Silence before the first frame is no fault
            heard.add(0, &[0; PACKET]);
            let stream: Vec<u8> = first.into_iter().chain((0..119).flat_map(|_| microphone.packet())).collect();
            stream.chunks(24).for_each(|part| heard.add(0, part));
            assert_eq!(heard.verdict(), (Verdict::Ok, "h2 120 in sequence, 0 not".into()));
            (0..3).for_each(|_| heard.add(1, &microphone.packet()[..]));
            microphone.packet();
            (0..3).for_each(|_| heard.add(0, &[7; PACKET]));
            assert_eq!(heard.verdict(), (Verdict::Fail, "h2 123 in sequence, 3 not".into()));
            let line = heard.to_string();
            assert!(line.contains(" status 0:304 1:3 tone FAIL h2 "), "{line}");
        }
    }

    #[test]
    fn the_test_tone_and_nothing_else_is_right() {
        let judge = |sound: &[(f64, f64)], count| {
            let mut heard = heard(VoiceCodec::Cvsd);
            tones(sound, count).chunks(PACKET).for_each(|part| heard.add(0, part));
            heard.verdict()
        };
        let both = [(1000.0, 5000.0), (1500.0, 5000.0)];
        let (verdict, notes) = judge(&both, 4 * RATE);
        assert_eq!(verdict, Verdict::Ok);
        assert!(notes.starts_with("1000 Hz ratio 0.500 (+1500 Hz 0.500) in 150/150"), "{notes}");
        assert_eq!(judge(&both[..1], 4 * RATE).0, Verdict::Ok);
        assert_eq!(judge(&both, RATE / 2), (Verdict::Pending, "(2400 samples)".into()));
        for wrong in [&both[1..], &[(1000.0, 5000.0), (700.0, 3000.0)], &[]] {
            assert_eq!(judge(wrong, 4 * RATE).0, Verdict::Fail, "{wrong:?}");
        }
    }
}
