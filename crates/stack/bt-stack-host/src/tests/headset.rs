//! The headphones as a headset: the service level connection (HFP) and the
//! audio connection, at the controller too

use bt_proto::rfcomm::{FLOW_AGREED, Frame, Kind, Message, Parameters, Parsed, SIGNALS_READY};
use bt_proto::sdp::{Element, uuid};

use super::fake::{HEADPHONES, World};

pub const RFCOMM: u16 = 3;
const CHANNEL: u8 = 7;
pub const SCO: u8 = 0x0C;
/// SCO packets a USB transport takes ahead
pub const AHEAD: usize = 20;

#[derive(Default)]
pub struct Headset {
    said_hello: bool,
    /// The audio connections asked for: voice setting, packet types
    pub setups: Vec<(u16, u16)>,
    /// ... before it was told that its codec is taken
    pub too_early: u32,
    waits_for_ok: bool,
    /// There is one
    pub audio: bool,
    /// Data of the SCO packets received
    pub heard: Vec<Vec<u8>>,
    /// The pipes of a transport like USB, as each was asked for
    pub pipes: Vec<Option<u16>>,
    /// SCO packets on their way, and those sent without room
    pub ahead: usize,
    pub overruns: u32,
    /// Those sent with a command or data packet on its way
    pub beside_others: u32,
}

impl World {
    // ---- the transport ----

    pub(super) fn set_pipes(&mut self, voice_setting: Option<u16>) {
        assert!(self.headset.audio || voice_setting.is_none(), "pipes without a link");
        self.headset.ahead = 0;
        self.headset.pipes.push(voice_setting);
    }

    pub(super) fn pipes_run(&self) -> bool {
        !self.how.no_pipes && self.headset.pipes.last().is_some_and(Option::is_some)
    }

    pub(super) fn has_sco_room(&self) -> bool {
        self.pipes_run() && self.headset.ahead < AHEAD
    }

    /// It copies the packet and says at once that it is out, whatever else
    /// is on its way
    pub(super) fn on_sco_queued(&mut self, packet: &[u8]) {
        self.headset.overruns += u32::from(!self.has_sco_room());
        self.headset.beside_others += u32::from(self.is_busy());
        self.headset.ahead += 1;
        self.pc().packet_sent();
        self.on_sco(packet);
        self.tells_room();
    }

    fn tells_room(&mut self) {
        if self.has_sco_room() {
            self.pc().deliver(4, &[0x6F, 0]);
        }
    }

    /// 3 ms go by: the bus takes a packet, and there is one received
    pub fn frame(&mut self, received: &[u8]) {
        self.headset.ahead = self.headset.ahead.saturating_sub(1);
        self.pc().deliver(3, received);
        self.tells_room();
    }

    // ---- the controller ----

    pub(super) fn on_sco(&mut self, packet: &[u8]) {
        assert_eq!((packet[0], usize::from(packet[2])), (SCO, packet.len() - 3));
        if self.headset.audio {
            self.headset.heard.push(packet[3..].to_vec());
        }
    }

    /// False: it is not about an audio connection
    pub(super) fn on_audio_command(&mut self, opcode: u16, params: &[u8]) -> bool {
        if opcode == 0x0406 {
            if params[0] != SCO {
                return false;
            }
            self.status(opcode);
            self.ends_audio(0x16);
            return true;
        }
        let word = |at| u16::from_le_bytes([params[at], params[at + 1]]);
        self.headset.too_early += u32::from(self.headset.waits_for_ok);
        self.headset.setups.push((word(12), word(15)));
        self.status(opcode);
        let status = self.how.esco.pop_front().unwrap_or(0);
        self.headset.audio = status == 0;
        let addr: Vec<u8> = HEADPHONES.iter().rev().copied().collect();
        let air = if word(12) == 0x0060 { 2 } else { 3 };
        self.event(0x2C, &[&[status, SCO, 0][..], &addr, &[2, 12, 2, 60, 0, 60, 0, air]].concat());
        true
    }

    pub fn ends_audio(&mut self, reason: u8) {
        if std::mem::take(&mut self.headset.audio) {
            self.event(0x05, &[0, SCO, 0, reason]);
        }
    }

    // ---- the headphones ----

    /// The protocols of the service an SDP request is for: the microphone's
    /// for the class hands-free (0x111E)
    pub(super) fn headset_protocols(&self, request: &[u8]) -> Element {
        let asked = request.windows(2).any(|w| w == [0x11, 0x1E]);
        if !asked || self.how.codecs.is_none() {
            return Element::Sequence(vec![]);
        }
        let l2cap = Element::Sequence(vec![Element::Uuid(uuid::L2CAP)]);
        Element::Sequence(vec![l2cap, Element::Sequence(vec![Element::Uuid(uuid::RFCOMM), Element::U8(CHANNEL)])])
    }

    fn rfcomm(&mut self, kind: Kind, dlci: u8, credits: Option<u8>, data: Vec<u8>) {
        let frame = Frame { credits, data, ..Frame::new(false, kind, dlci) };
        self.send(self.channel_to(RFCOMM), &frame.encode());
    }

    fn says(&mut self, dlci: u8, text: &str) {
        // Commands come one by one, and may come in one frame
        self.rfcomm(Kind::Uih, dlci, Some(1), text.as_bytes().to_vec());
    }

    pub(super) fn on_rfcomm(&mut self, payload: &[u8]) {
        let f = Frame::parse(payload, true).unwrap();
        match f.kind {
            Kind::Sabm | Kind::Disc => {
                self.headset.said_hello = false;
                self.rfcomm(Kind::Ua, f.dlci, None, vec![]);
            }
            Kind::Uih if f.dlci == 0 => self.on_control(&f.data),
            Kind::Uih if !f.data.is_empty() => {
                self.rfcomm(Kind::Uih, f.dlci, Some(1), vec![]);
                let text = String::from_utf8(f.data).unwrap();
                if text.contains("OK") {
                    self.headset.waits_for_ok = false;
                }
                if let Some((_, codec)) = text.split_once("+BCS:") {
                    self.headset.waits_for_ok = true;
                    self.says(f.dlci, &format!("AT+BCS={}\r", codec.trim()));
                }
            }
            _ => {}
        }
    }

    fn on_control(&mut self, data: &[u8]) {
        let Parsed::Message { command: true, message } = Message::parse(data).unwrap() else { return };
        let answer = match message {
            Message::Parameters(p) => Message::Parameters(Parameters { flow: FLOW_AGREED, credits: 7, ..p }),
            m => m,
        };
        self.rfcomm(Kind::Uih, 0, None, answer.encode(false));
        let Message::ModemStatus { dlci, .. } = answer else { return };
        if !std::mem::replace(&mut self.headset.said_hello, true) {
            let ready = Message::ModemStatus { dlci, signals: SIGNALS_READY };
            self.rfcomm(Kind::Uih, 0, None, ready.encode(true));
            let codecs = self.how.codecs.unwrap_or("1");
            self.says(dlci, &format!("AT+BRSF=128\rAT+BAC={codecs}\r"));
            self.says(dlci, "AT+CMER=3,0,0,1\r");
        }
    }
}
