//! Takes the stream that emulated headphones received out of their capture,
//! for the emulated phone to play again.

use std::collections::BTreeMap;
use std::path::Path;

pub use bluecaster_emu_headset::phone::Replay;

use crate::pklg;

const AVDTP_PSM: u16 = 0x0019;
const SIGNALLING: u16 = 0x0001;
const CONNECTION_REQUEST: u8 = 0x02;
const CONNECTION_RESPONSE: u8 = 0x03;
const SET_CONFIGURATION: u8 = 0x03;
const COMMAND: u8 = 0;
const ACCEPT: u8 = 2;
const MEDIA_CODEC: u8 = 7;

/// An L2CAP message of a capture
struct Message {
    time: f64,
    link: u16,
    incoming: bool,
    channel: u16,
    body: Vec<u8>,
}

fn word(bytes: &[u8]) -> Option<u16> {
    Some(u16::from_le_bytes(*bytes.first_chunk()?))
}

/// Puts the messages together from their ACL packets
fn messages(capture: &[u8]) -> Vec<Message> {
    let (mut partial, mut found) = (BTreeMap::<(u16, bool), Vec<u8>>::new(), Vec::new());
    for record in pklg::records(capture) {
        let incoming = match record.kind {
            pklg::ACL_SENT => false,
            pklg::ACL_RECEIVED => true,
            _ => continue,
        };
        let [a, b, _, _, data @ ..] = record.packet else { continue };
        let (link, continues) = (u16::from_le_bytes([*a, b & 0x0F]), b >> 4 & 3 == 1);
        let key = (link, incoming);
        if !continues {
            partial.insert(key, Vec::new());
        }
        let Some(message) = partial.get_mut(&key) else { continue };
        message.extend(data);
        let whole = word(message).is_some_and(|length| message.len() >= 4 + usize::from(length));
        if whole && let Some(message) = partial.remove(&key) {
            let (length, channel) = (usize::from(message[0]) | usize::from(message[1]) << 8, &message[2..4]);
            let channel = u16::from_le_bytes([channel[0], channel[1]]);
            found.push(Message { time: record.time, link, incoming, channel, body: message[4..4 + length].to_vec() });
        }
    }
    found
}

/// The AVDTP channels of a link as they open: the one the capturing side
/// receives on, and the one it sends to
#[derive(Default)]
struct Channels {
    asked: BTreeMap<(u16, bool, u8), (u16, u16)>,
    open: BTreeMap<u16, Vec<(u16, u16)>>,
}

impl Channels {
    fn signalled(&mut self, message: &Message) {
        let mut rest = &message.body[..];
        while let [code, id, a, b, more @ ..] = rest {
            let length = usize::from(u16::from_le_bytes([*a, *b]));
            let Some((data, after)) = more.split_at_checked(length) else { return };
            match (*code, data) {
                (CONNECTION_REQUEST, [a, b, c, d, ..]) => {
                    let request = (u16::from_le_bytes([*a, *b]), u16::from_le_bytes([*c, *d]));
                    self.asked.insert((message.link, message.incoming, *id), request);
                }
                (CONNECTION_RESPONSE, [a, b, c, d, 0, 0, ..]) => {
                    let request = self.asked.remove(&(message.link, !message.incoming, *id));
                    let (theirs, ours) = (u16::from_le_bytes([*a, *b]), u16::from_le_bytes([*c, *d]));
                    if request.is_some_and(|(psm, _)| psm == AVDTP_PSM) {
                        // An answer that came in is about a channel asked for here
                        let pair = if message.incoming { (ours, theirs) } else { (theirs, ours) };
                        self.open.entry(message.link).or_default().push(pair);
                    }
                }
                _ => {}
            }
            rest = after;
        }
    }

    /// Which one of its link a message is on
    fn of(&self, message: &Message) -> Option<usize> {
        let on = |(receives, sends): &(u16, u16)| message.channel == if message.incoming { *receives } else { *sends };
        self.open.get(&message.link)?.iter().position(on)
    }
}

fn codec_of(mut services: &[u8]) -> Option<Vec<u8>> {
    while let [category, length, rest @ ..] = services {
        let (value, after) = rest.split_at_checked(usize::from(*length))?;
        if *category == MEDIA_CODEC {
            return Some(value.to_vec());
        }
        services = after;
    }
    None
}

/// The first configuration the capturing headphones accepted, and the media
/// packets after it
pub fn extract(capture: &[u8]) -> Option<Replay> {
    let (mut channels, mut asked) = (Channels::default(), BTreeMap::new());
    let (mut codec, mut start, mut packets) = (None, None, Vec::new());
    for message in messages(capture) {
        if message.channel == SIGNALLING {
            channels.signalled(&message);
            continue;
        }
        match (channels.of(&message), &message.body[..]) {
            (Some(0), [header, signal, rest @ ..]) if signal & 0x3F == SET_CONFIGURATION && codec.is_none() => {
                let label = header >> 4;
                match header & 0x0F {
                    COMMAND if message.incoming => _ = asked.insert(label, rest.get(2..).and_then(codec_of)),
                    ACCEPT if !message.incoming => codec = asked.remove(&label).flatten(),
                    _ => {}
                }
            }
            (Some(1), packet) if message.incoming && codec.is_some() => {
                let start = *start.get_or_insert(message.time);
                packets.push((((message.time - start) * 1e6).round() / 1e6, packet.to_vec()));
            }
            _ => {}
        }
    }
    codec.map(|codec| Replay { codec, packets })
}

/// Sends the packets at the stream's average pace, as they all have the same
/// length: what held the PC up while it was recorded is not the phone's
pub fn even_out(replay: &mut Replay) {
    let count = replay.packets.len() as f64;
    let middle = (count - 1.0) / 2.0;
    let mean = replay.packets.iter().map(|(time, _)| time).sum::<f64>() / count;
    let (mut together, mut squares) = (0.0, 0.0);
    for (i, (time, _)) in replay.packets.iter().enumerate() {
        let off = i as f64 - middle;
        together += off * (time - mean);
        squares += off * off;
    }
    if squares > 0.0 {
        let pace = together / squares;
        replay.packets.iter_mut().enumerate().for_each(|(i, (time, _))| *time = i as f64 * pace);
    }
}

pub fn read(capture: &Path) -> Result<Replay, String> {
    let bytes = std::fs::read(capture).map_err(|e| format!("{}: {e}", capture.display()))?;
    extract(&bytes).ok_or_else(|| format!("{}: no accepted configuration in it", capture.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(micros: u32, kind: u8, packet: &[u8]) -> Vec<u8> {
        let head = [(packet.len() as u32 + 9).to_be_bytes(), 7u32.to_be_bytes(), micros.to_be_bytes()].concat();
        [&head[..], &[kind], packet].concat()
    }

    fn l2cap(channel: u16, body: &[u8]) -> Vec<u8> {
        [&(body.len() as u16).to_le_bytes(), &channel.to_le_bytes(), body].concat()
    }

    fn acl(first: bool, data: &[u8]) -> Vec<u8> {
        [&[0x05, if first { 0x20 } else { 0x10 }][..], &(data.len() as u16).to_le_bytes(), data].concat()
    }

    #[test]
    fn a_hold_up_while_recording_is_evened_out() {
        // 500 packets, one of them 90 ms late with those behind it
        let time = |i: i32| f64::from(i) * 0.01 + if (200..209).contains(&i) { f64::from(209 - i) * 0.01 } else { 0.0 };
        let mut replay = Replay { codec: vec![], packets: (0..500).map(|i| (time(i), vec![])).collect() };
        even_out(&mut replay);
        let gaps: Vec<f64> = replay.packets.windows(2).map(|p| p[1].0 - p[0].0).collect();
        assert!(gaps.iter().all(|gap| (gap - 0.01).abs() < 0.000_01), "{gaps:?}");
        for few in [0, 1] {
            let mut replay = Replay { codec: vec![], packets: vec![(0.0, vec![]); few] };
            even_out(&mut replay);
            assert_eq!(replay.packets, vec![(0.0, vec![]); few]);
        }
    }

    #[test]
    fn a_stream_is_taken_out_of_a_capture() {
        let mut capture = Vec::new();
        let mut time = 0;
        let mut add = |kind, message: Vec<u8>| {
            // In two packets
            let (a, b) = message.split_at(5);
            capture.extend(record(time, kind, &acl(true, a)));
            capture.extend(record(time, kind, &acl(false, b)));
            time += 1000;
        };
        let (incoming, sent) = (pklg::ACL_RECEIVED, pklg::ACL_SENT);
        // The PC opens the signalling channel (theirs 0x40, ours 0x50), then
        // the media channel
        add(incoming, l2cap(1, &[2, 1, 4, 0, 0x19, 0, 0x40, 0]));
        add(sent, l2cap(1, &[3, 1, 8, 0, 0x50, 0, 0x40, 0, 0, 0, 0, 0]));
        let sbc = [0, 0, 0x21, 0x15, 2, 53];
        let configure = |label: u8, codec: &[u8]| [&[label << 4, 3, 4, 4, 1, 0, 7, 6], codec].concat();
        add(incoming, l2cap(0x50, &configure(1, &[0, 0, 1, 1, 1, 1])));
        add(sent, l2cap(0x40, &[0x13, 3, 0, 0x29]));
        add(incoming, l2cap(0x50, &configure(2, &sbc)));
        add(sent, l2cap(0x40, &[0x22, 3]));
        add(incoming, l2cap(1, &[2, 2, 4, 0, 0x19, 0, 0x41, 0]));
        add(sent, l2cap(1, &[3, 2, 8, 0, 0x51, 0, 0x41, 0, 0, 0, 0, 0]));
        add(incoming, l2cap(0x51, &[0x80, 1, 2]));
        add(incoming, l2cap(0x52, &[9, 9, 9]));
        add(incoming, l2cap(0x51, &[0x80, 3, 4]));
        let replay = extract(&capture).expect("a stream");
        assert_eq!(replay.codec, sbc);
        assert_eq!(replay.packets, [(0.0, vec![0x80, 1, 2]), (0.002, vec![0x80, 3, 4])]);
        assert_eq!(replay.seconds(), 0.002);
        assert_eq!(extract(&[]), None);
    }
}
