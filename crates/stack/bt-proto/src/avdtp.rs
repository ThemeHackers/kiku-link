//! AVDTP signaling (AVDTP 1.3, 8): messages, how they are split over
//! packets, and the service capabilities

use crate::ParseError;
use crate::wire::{Put, Reader};

/// Signal identifiers (8.5)
pub mod signal {
    pub const DISCOVER: u8 = 0x01;
    pub const GET_CAPABILITIES: u8 = 0x02;
    pub const SET_CONFIGURATION: u8 = 0x03;
    pub const GET_CONFIGURATION: u8 = 0x04;
    pub const RECONFIGURE: u8 = 0x05;
    pub const OPEN: u8 = 0x06;
    pub const START: u8 = 0x07;
    pub const CLOSE: u8 = 0x08;
    pub const SUSPEND: u8 = 0x09;
    pub const ABORT: u8 = 0x0A;
    pub const SECURITY_CONTROL: u8 = 0x0B;
    pub const GET_ALL_CAPABILITIES: u8 = 0x0C;
    pub const DELAY_REPORT: u8 = 0x0D;
}

/// Error codes (8.20.6)
pub mod error {
    pub const BAD_LENGTH: u8 = 0x11;
    pub const BAD_ACP_SEID: u8 = 0x12;
    pub const SEP_IN_USE: u8 = 0x13;
    pub const SEP_NOT_IN_USE: u8 = 0x14;
    pub const BAD_SERV_CATEGORY: u8 = 0x17;
    pub const BAD_PAYLOAD_FORMAT: u8 = 0x18;
    pub const NOT_SUPPORTED_COMMAND: u8 = 0x19;
    pub const INVALID_CAPABILITIES: u8 = 0x1A;
    pub const UNSUPPORTED_CONFIGURATION: u8 = 0x29;
    pub const BAD_STATE: u8 = 0x31;
}

/// Service categories (8.21)
pub mod category {
    pub const MEDIA_TRANSPORT: u8 = 0x01;
    pub const CONTENT_PROTECTION: u8 = 0x04;
    pub const MEDIA_CODEC: u8 = 0x07;
    pub const DELAY_REPORTING: u8 = 0x08;
}

/// Media type audio
pub const MEDIA_AUDIO: u8 = 0;
/// Stream endpoint IDs go from 1 to 62
pub const MAX_SEID: u8 = 62;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageKind {
    Command,
    /// The signal itself is unknown
    GeneralReject,
    Accept,
    Reject,
}

impl MessageKind {
    fn from_bits(v: u8) -> MessageKind {
        match v & 3 {
            0 => MessageKind::Command,
            1 => MessageKind::GeneralReject,
            2 => MessageKind::Accept,
            _ => MessageKind::Reject,
        }
    }

    fn bits(self) -> u8 {
        match self {
            MessageKind::Command => 0,
            MessageKind::GeneralReject => 1,
            MessageKind::Accept => 2,
            MessageKind::Reject => 3,
        }
    }
}

/// A whole signaling message
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// Pairs a response with its command (4 bits)
    pub label: u8,
    pub kind: MessageKind,
    /// 6 bits
    pub signal: u8,
    pub data: Vec<u8>,
}

const PACKET_SINGLE: u8 = 0;
const PACKET_START: u8 = 1;
const PACKET_CONTINUE: u8 = 2;
const PACKET_END: u8 = 3;

/// The longest message put together from fragments. A stream endpoint's
/// capabilities are far shorter.
const MAX_MESSAGE: usize = 4096;

impl Message {
    /// The packets of the message on a channel that takes `mtu` bytes (at
    /// least 48, L2CAP's minimum)
    pub fn packets(&self, mtu: usize) -> Vec<Vec<u8>> {
        let mtu = mtu.max(crate::l2cap::MIN_MTU.into());
        let header = |kind: u8| self.label << 4 | kind << 2 | self.kind.bits();
        let signal = self.signal & 0x3F;
        if self.data.len() + 2 <= mtu {
            let mut p = vec![header(PACKET_SINGLE), signal];
            p.extend_from_slice(&self.data);
            return vec![p];
        }
        let (first, rest) = self.data.split_at(mtu - 3);
        let parts = rest.chunks(mtu - 1);
        let mut start = vec![header(PACKET_START), (1 + parts.len()).min(255) as u8, signal];
        start.extend_from_slice(first);
        let mut out = vec![start];
        let last = parts.len() - 1;
        for (i, part) in parts.enumerate() {
            let mut p = vec![header(if i == last { PACKET_END } else { PACKET_CONTINUE })];
            p.extend_from_slice(part);
            out.push(p);
        }
        out
    }
}

/// Puts the packets of a signaling channel together to messages
#[derive(Debug, Default)]
pub struct Assembler {
    /// The message whose start came, and the packets still to come
    partial: Option<(Message, u8)>,
}

impl Assembler {
    /// Takes the next packet; gives the message it completes. After an
    /// error the next start or single packet begins anew.
    pub fn push(&mut self, packet: &[u8]) -> Result<Option<Message>, ParseError> {
        let mut r = Reader::new(packet);
        let header = r.u8()?;
        let (label, kind) = (header >> 4, MessageKind::from_bits(header));
        match header >> 2 & 3 {
            PACKET_SINGLE => {
                self.partial = None;
                let signal = r.u8()? & 0x3F;
                Ok(Some(Message { label, kind, signal, data: r.rest().to_vec() }))
            }
            PACKET_START => {
                self.partial = None;
                let packets = r.u8()?;
                let signal = r.u8()? & 0x3F;
                if packets < 2 {
                    return Err(ParseError::Invalid("number of signal packets"));
                }
                self.partial = Some((Message { label, kind, signal, data: r.rest().to_vec() }, packets - 1));
                Ok(None)
            }
            packet_type => {
                let bad = Err(ParseError::Invalid("fragment of a signaling message"));
                let Some((mut message, left)) = self.partial.take() else { return bad };
                let last = packet_type == PACKET_END;
                if message.label != label
                    || message.kind != kind
                    || last != (left == 1)
                    || message.data.len() + r.remaining() > MAX_MESSAGE
                {
                    return bad;
                }
                message.data.extend_from_slice(r.rest());
                if last {
                    return Ok(Some(message));
                }
                self.partial = Some((message, left - 1));
                Ok(None)
            }
        }
    }
}

/// A stream endpoint in a Discover response
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SepInfo {
    pub seid: u8,
    pub in_use: bool,
    pub media_type: u8,
    pub sink: bool,
}

impl SepInfo {
    pub fn encode_all(seps: &[SepInfo]) -> Vec<u8> {
        seps.iter()
            .flat_map(|s| [s.seid << 2 | u8::from(s.in_use) << 1, s.media_type << 4 | u8::from(s.sink) << 3])
            .collect()
    }

    /// Endpoints with an ID out of range are left out
    pub fn parse_all(data: &[u8]) -> Vec<SepInfo> {
        let read =
            |[a, b]: &[u8; 2]| SepInfo { seid: a >> 2, in_use: a & 2 != 0, media_type: b >> 4, sink: b & 8 != 0 };
        let seps = data.as_chunks::<2>().0.iter().map(read);
        seps.filter(|s| (1..=MAX_SEID).contains(&s.seid)).collect()
    }
}

/// A stream endpoint ID as the only field of a command
pub fn seid_byte(seid: u8) -> u8 {
    seid << 2
}

/// The endpoint ID in a command's first byte
pub fn parse_seid(byte: u8) -> u8 {
    byte >> 2
}

/// One service capability
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capability {
    pub category: u8,
    pub data: Vec<u8>,
}

impl Capability {
    pub fn new(category: u8) -> Capability {
        Capability { category, data: Vec::new() }
    }

    /// An audio codec's capability or configuration
    pub fn audio_codec(codec_type: u8, info: &[u8]) -> Capability {
        let mut data = vec![MEDIA_AUDIO << 4, codec_type];
        data.extend_from_slice(info);
        Capability { category: category::MEDIA_CODEC, data }
    }

    /// The codec type and information of an audio codec
    pub fn as_audio_codec(&self) -> Option<(u8, &[u8])> {
        match self.data.as_slice() {
            [media, codec_type, info @ ..] if self.category == category::MEDIA_CODEC && media >> 4 == MEDIA_AUDIO => {
                Some((*codec_type, info))
            }
            _ => None,
        }
    }

    pub fn encode_all(capabilities: &[Capability]) -> Vec<u8> {
        let mut p = Vec::new();
        for c in capabilities {
            let data = &c.data[..c.data.len().min(255)];
            p.put_u8(c.category);
            p.put_u8(data.len() as u8);
            p.extend_from_slice(data);
        }
        p
    }

    pub fn parse_all(data: &[u8]) -> Result<Vec<Capability>, ParseError> {
        let mut r = Reader::new(data);
        let mut out = Vec::new();
        while !r.is_empty() {
            let category = r.u8()?;
            let len = r.u8()?;
            out.push(Capability { category, data: r.take(len.into())?.to_vec() });
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(data: Vec<u8>) -> Message {
        Message { label: 5, kind: MessageKind::Accept, signal: signal::GET_ALL_CAPABILITIES, data }
    }

    #[test]
    fn single_packets() {
        let m = Message { label: 1, kind: MessageKind::Command, signal: signal::DISCOVER, data: vec![] };
        assert_eq!(m.packets(672), [[0x10, 0x01]]);
        assert_eq!(Assembler::default().push(&[0x10, 0x01]), Ok(Some(m)));
        let reject = Assembler::default().push(&[0x13, 0x03, 0x07, 0x29]).unwrap().unwrap();
        assert_eq!((reject.kind, reject.signal, reject.data), (MessageKind::Reject, 3, vec![0x07, 0x29]));
        assert_eq!(Assembler::default().push(&[0x11, 0x3F]).unwrap().unwrap().kind, MessageKind::GeneralReject);
    }

    #[test]
    fn fragments_byte_by_byte() {
        let m = message((0..100).collect());
        let packets = m.packets(48);
        assert_eq!(packets.iter().map(Vec::len).collect::<Vec<_>>(), [48, 48, 9]);
        assert_eq!(packets[0][..4], [0x56, 3, 0x0C, 0]);
        assert_eq!(packets[1][..2], [0x5A, 45]);
        assert_eq!(packets[2][..2], [0x5E, 92]);
        let mut a = Assembler::default();
        assert_eq!(a.push(&packets[0]), Ok(None));
        assert_eq!(a.push(&packets[1]), Ok(None));
        assert_eq!(a.push(&packets[2]), Ok(Some(m)));
    }

    #[test]
    fn sizes_around_each_boundary_come_back() {
        for len in [0, 45, 46, 47, 48, 92, 93, 139, 140, 1000] {
            let m = message(vec![7; len]);
            let mut a = Assembler::default();
            let mut got = None;
            for p in m.packets(48) {
                assert!(p.len() <= 48);
                assert_eq!(got, None);
                got = a.push(&p).unwrap();
            }
            assert_eq!(got, Some(m), "{len}");
        }
    }

    #[test]
    fn broken_fragments_are_dropped_and_the_next_message_is_read() {
        let packets = message(vec![1; 100]).packets(48);
        let mut a = Assembler::default();
        // No start
        assert!(a.push(&packets[1]).is_err());
        // The end too early
        assert_eq!(a.push(&packets[0]), Ok(None));
        assert!(a.push(&packets[2]).is_err());
        // Another message's fragment
        assert_eq!(a.push(&packets[0]), Ok(None));
        let mut other = packets[1].clone();
        other[0] ^= 0x10;
        assert!(a.push(&other).is_err());
        // A single packet in between begins anew
        assert_eq!(a.push(&packets[0]), Ok(None));
        assert!(a.push(&[0x10, 0x01]).unwrap().is_some());
        assert!(a.push(&packets[1]).is_err());
        for bad in [&[][..], &[0x10], &[0x14], &[0x14, 3], &[0x14, 1, 1]] {
            assert!(a.push(bad).is_err());
        }
    }

    #[test]
    fn endless_fragments_end_at_the_limit() {
        let mut a = Assembler::default();
        assert_eq!(a.push(&[0x54, 255, 1]), Ok(None));
        let mut p = vec![0x58];
        p.resize(1000, 0);
        let results: Vec<_> = (0..6).map(|_| a.push(&p).is_ok()).collect();
        assert_eq!(results, [true, true, true, true, false, false]);
    }

    #[test]
    fn endpoints() {
        let seps = [
            SepInfo { seid: 1, in_use: false, media_type: 0, sink: true },
            SepInfo { seid: 62, in_use: true, media_type: 1, sink: false },
        ];
        assert_eq!(SepInfo::encode_all(&seps), [0x04, 0x08, 0xFA, 0x10]);
        assert_eq!(SepInfo::parse_all(&[0x04, 0x08, 0xFA, 0x10, 0x00, 0x08, 0x99]), seps);
    }

    #[test]
    fn capabilities() {
        let caps = [
            Capability::new(category::MEDIA_TRANSPORT),
            Capability::audio_codec(0, &[0x21, 0x15, 2, 53]),
            Capability::new(category::DELAY_REPORTING),
        ];
        let bytes = [1, 0, 7, 6, 0, 0, 0x21, 0x15, 2, 53, 8, 0];
        assert_eq!(Capability::encode_all(&caps), bytes);
        let parsed = Capability::parse_all(&bytes).unwrap();
        assert_eq!(parsed, caps);
        assert_eq!(parsed[1].as_audio_codec(), Some((0, &[0x21, 0x15, 2, 53][..])));
        assert_eq!(parsed[0].as_audio_codec(), None);
        assert_eq!(Capability::parse_all(&bytes[..9]), Err(ParseError::Truncated));
        assert_eq!(Capability::parse_all(&[7]), Err(ParseError::Truncated));
    }
}
