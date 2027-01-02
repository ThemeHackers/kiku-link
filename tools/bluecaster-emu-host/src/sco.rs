//! Voice connections on a BR/EDR link: SCO and eSCO (Core Vol 4 Part E,
//! 7.1.26 to 7.1.28, 7.7.35 and 5.4.3), with the settings of the Hands-Free Profile.

use std::collections::BTreeMap;

use crate::hci::error;
use crate::hci::{command as cmd, h4};
use crate::host::Then;
use crate::wire::Reader;
use crate::{Address, Event, Failure, Host, Reply, Ticket};

const LINK_TYPE_SCO: u8 = 0;
const LINK_TYPE_ESCO: u8 = 2;
/// Bytes a second on air, each way
const BANDWIDTH: u32 = 8000;
/// EV3 and 2-EV3: the bits of the other EDR types leave them out
const PACKET_TYPES: u16 = 0x0388;
/// Retransmissions for the quality of the link
const QUALITY: u8 = 2;

/// What goes over a voice connection
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Voice {
    /// 16-bit samples at 8 kHz, which the controllers carry as CVSD
    /// (HFP 1.9, 5.7.1.2, S4)
    Cvsd,
    /// The frames of a codec, left as they are (5.7.1.3, T2)
    Transparent,
}

impl Voice {
    /// The longest delay in milliseconds, and the voice setting
    /// (Core Vol 4 Part E, 6.12)
    fn settings(self) -> (u16, u16) {
        match self {
            Voice::Cvsd => (12, 0x0060),
            Voice::Transparent => (13, 0x0043),
        }
    }
}

#[derive(Default)]
pub(crate) struct Sco {
    /// The application answers requests
    asked: bool,
    /// The controller's buffers, if it tells when one is free again
    pub(crate) buffers: Option<usize>,
    /// Packets in those buffers, for each connection
    connections: BTreeMap<u16, usize>,
    /// Asked for by this host: the link, and who waits
    pub(crate) opening: BTreeMap<u16, Ticket>,
}

/// What both the question and the answer have
fn parameters(voice: Voice) -> Vec<u8> {
    let (delay, setting) = voice.settings();
    let rate = BANDWIDTH.to_le_bytes();
    let types = PACKET_TYPES.to_le_bytes();
    [&rate[..], &rate, &delay.to_le_bytes(), &setting.to_le_bytes(), &[QUALITY], &types].concat()
}

impl Host {
    /// Opens a voice connection on a BR/EDR link. The reply has its handle
    pub fn open_voice(&mut self, link: u16, voice: Voice) -> Ticket {
        let ticket = self.tickets.new_ticket();
        if self.links.get(&link).is_none_or(|l| l.link.le) {
            self.fail(ticket, Failure::LinkDown);
        } else if *self.sco.opening.entry(link).or_insert(ticket) != ticket {
            self.fail(ticket, Failure::Other("another voice connection is being opened".into()));
        } else {
            let parameters = [&link.to_le_bytes()[..], &parameters(voice)].concat();
            self.command(cmd::SETUP_SYNCHRONOUS_CONNECTION, &parameters, Then::UnlessRefused(ticket));
        }
        ticket
    }

    /// Ends a voice connection; its link stays. [`Event::VoiceDown`] follows
    pub fn end_voice(&mut self, voice: u16) {
        if self.sco.connections.contains_key(&voice) {
            let [low, high] = voice.to_le_bytes();
            self.command(cmd::DISCONNECT, &[low, high, error::REMOTE_USER_TERMINATED], Then::Nothing);
        }
    }

    /// The link is gone, and with it what was being opened on it
    pub(crate) fn voice_link_lost(&mut self, link: u16) {
        if let Some(ticket) = self.sco.opening.remove(&link) {
            self.fail(ticket, Failure::LinkDown);
        }
    }

    /// Lets others open voice connections, which come as
    /// [`Event::VoiceAsked`]. Otherwise all are refused.
    pub fn take_voice(&mut self) {
        self.sco.asked = true;
    }

    /// Answers [`Event::VoiceAsked`]
    pub fn accept_voice(&mut self, from: Address, voice: Voice) {
        let parameters = [&from.to_wire()[..], &parameters(voice)].concat();
        self.command(cmd::ACCEPT_SYNCHRONOUS_CONNECTION, &parameters, Then::Nothing);
    }

    /// ... or refuses, with an error code of HCI
    pub fn reject_voice(&mut self, from: Address, reason: u8) {
        let parameters = [&from.to_wire()[..], &[reason]].concat();
        self.command(cmd::REJECT_SYNCHRONOUS_CONNECTION, &parameters, Then::Nothing);
    }

    /// Whether this is a request for voice
    pub(crate) fn on_voice_asked(&mut self, from: Address, kind: u8) -> bool {
        const LIMITED_RESOURCES: u8 = 0x0D;
        if !matches!(kind, LINK_TYPE_SCO | LINK_TYPE_ESCO) {
            return false;
        }
        match self.classic_link(from).filter(|_| self.sco.asked) {
            Some(link) => self.tell(Event::VoiceAsked { link, extended: kind == LINK_TYPE_ESCO }),
            None => self.reject_voice(from, LIMITED_RESOURCES),
        }
        true
    }

    pub(crate) fn on_voice_complete(&mut self, mut r: Reader<'_>) -> Option<()> {
        let (status, voice, from) = (r.u8()?, r.handle()?, Address::from_wire(r.array()?, false));
        let link = self.classic_link(from)?;
        if let Some(ticket) = self.sco.opening.remove(&link.handle) {
            let result = if status == 0 { Ok(Reply::Link(voice)) } else { Err(Failure::Status(status)) };
            self.tickets.finish(ticket, result);
        }
        if status == 0 {
            // Link type, interval, retransmission window, two lengths
            let air_mode = r.bytes(1 + 1 + 1 + 2 + 2).and_then(|_| r.u8())?;
            self.sco.connections.insert(voice, 0);
            self.tell(Event::VoiceUp { link, voice, air_mode });
        } else {
            self.tell(Event::VoiceFailed { link, reason: status });
        }
        Some(())
    }

    /// Whether `handle` is one of a voice connection
    pub(crate) fn voice_ended(&mut self, handle: u16, reason: u8) -> bool {
        let known = self.sco.connections.remove(&handle).is_some();
        if known {
            self.tell(Event::VoiceDown { voice: handle, reason });
        }
        known
    }

    pub(crate) fn on_sco(&mut self, packet: &[u8]) -> Option<()> {
        let mut r = Reader(packet);
        let (head, length) = (r.u16()?, r.u8()?);
        let (voice, status) = (head & 0x0FFF, (head >> 12 & 3) as u8);
        let data = r.bytes(length.into())?.to_vec();
        self.sco.connections.get(&voice)?;
        self.tell(Event::VoiceData { voice, status, data });
        Some(())
    }

    /// Whether the controller has a free buffer for voice. One that does not
    /// tell of its buffers is taken to have one always.
    pub fn takes_more_voice(&self) -> bool {
        self.sco.buffers.is_none_or(|n| self.sco.connections.values().sum::<usize>() < n)
    }

    /// Sends a packet at once. The caller keeps the pace of the connection,
    /// and asks [`Host::takes_more_voice`] first.
    pub fn send_voice(&mut self, voice: u16, data: &[u8]) {
        let Some(in_controller) = self.sco.connections.get_mut(&voice) else { return };
        *in_controller += 1;
        self.send_packet([&[h4::SCO][..], &voice.to_le_bytes(), &[data.len() as u8], data].concat());
    }

    pub(crate) fn voice_sent(&mut self, handle: u16, count: u16) {
        if let Some(in_controller) = self.sco.connections.get_mut(&handle) {
            *in_controller = in_controller.saturating_sub(count.into());
        }
    }

    /// The controller has these buffers for voice: it is to tell when one of
    /// them is free again, if it can
    pub(crate) fn set_voice_buffers(&mut self, packets: u16) {
        if packets > 0 && self.supports(cmd::WRITE_SYNCHRONOUS_FLOW_CONTROL) {
            self.sco.buffers = Some(packets.into());
            self.command(cmd::WRITE_SYNCHRONOUS_FLOW_CONTROL, &[1], Then::Nothing);
        }
    }
}
