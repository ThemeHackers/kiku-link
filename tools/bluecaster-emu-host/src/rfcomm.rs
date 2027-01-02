//! RFCOMM with credit based flow control (RFCOMM 1.2, 3GPP TS 07.10).

use std::collections::{BTreeMap, VecDeque};

use crate::l2cap::{ChannelId, OWN_MTU};
use crate::{Event, Failure, Host, Reply, StreamId, Ticket};

/// All streams between two devices share one of these, over one L2CAP channel
pub(crate) struct Multiplexer {
    link: u16,
    /// This side opened it
    initiator: bool,
    up: bool,
    streams: BTreeMap<u8, Stream>,
    closing: Option<Ticket>,
}

struct Stream {
    id: StreamId,
    outgoing: bool,
    state: State,
    /// Who waits for it to open, or to close
    ticket: Option<Ticket>,
    /// The most data in a frame, both ways
    frame_size: usize,
    /// Frames this side may still send
    credits: u32,
    /// Frames the other side may still send
    granted: u32,
    waiting: VecDeque<Vec<u8>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// Parameters are being settled
    Negotiating,
    /// SABM sent, or expected
    Connecting,
    /// Modem status exchanged, the last step
    Starting,
    Open,
    Closing,
}

mod control {
    pub const SABM: u8 = 0x2F;
    pub const UA: u8 = 0x63;
    pub const DM: u8 = 0x0F;
    pub const DISC: u8 = 0x43;
    pub const UIH: u8 = 0xEF;
    /// Poll or final; on UIH: a byte with credits follows
    pub const POLL: u8 = 0x10;
}

/// Commands on DLCI 0: the type byte without its C/R bit
mod command {
    pub const PARAMETERS: u8 = 0x81;
    pub const MODEM_STATUS: u8 = 0xE1;
    pub const TEST: u8 = 0x21;
    pub const PORT: u8 = 0x91;
    pub const LINE_STATUS: u8 = 0x51;
    pub const NOT_SUPPORTED: u8 = 0x11;
    /// Set in a command, not set in its answer
    pub const IS_COMMAND: u8 = 0x02;
}

/// Room for the header, the credits and the check in an L2CAP frame
const OVERHEAD: usize = 6;
/// The first credits given in the parameters; the field has three bits
const FIRST_CREDITS: u8 = 7;
/// How many frames may be under way to this side
const WINDOW: u32 = 32;
/// Ready to receive, in the modem status
const READY: u8 = 0x8D;

/// The check sequence of TS 07.10 (5.2.1.6)
fn check(bytes: &[u8]) -> u8 {
    let step = |crc: u8, byte: &u8| (0..8).fold(crc ^ byte, |c, _| if c & 1 != 0 { c >> 1 ^ 0xE0 } else { c >> 1 });
    0xFF - bytes.iter().fold(0xFF, step)
}

struct Frame<'a> {
    dlci: u8,
    control: u8,
    credits: u32,
    data: &'a [u8],
}

fn read_frame(bytes: &[u8]) -> Option<Frame<'_>> {
    let (&[address, control], mut rest) = bytes.split_first_chunk()?;
    let mut head = 3;
    let length = match rest {
        [low, after @ ..] if low & 1 != 0 => {
            rest = after;
            usize::from(low >> 1)
        }
        [low, high, after @ ..] => {
            rest = after;
            head = 4;
            usize::from(low >> 1) | usize::from(*high) << 7
        }
        _ => return None,
    };
    let kind = control & !control::POLL;
    let mut credits = 0;
    if kind == control::UIH && control & control::POLL != 0 {
        let (given, after) = rest.split_first()?;
        (credits, rest) = (u32::from(*given), after);
    }
    let (data, after) = rest.split_at_checked(length)?;
    let covered = if kind == control::UIH { 2 } else { head };
    (after.first() == Some(&check(&bytes[..covered]))).then_some(Frame {
        dlci: address >> 2,
        control: kind,
        credits,
        data,
    })
}

/// `command`: the C/R bit is that of a command of this side
fn write_frame(initiator: bool, command: bool, dlci: u8, control: u8, credits: Option<u8>, data: &[u8]) -> Vec<u8> {
    let bit = u8::from(initiator == command);
    let mut frame = vec![dlci << 2 | bit << 1 | 1, control];
    match data.len() {
        short @ 0..=127 => frame.push((short as u8) << 1 | 1),
        long => frame.extend([(long as u8) << 1, (long >> 7) as u8]),
    }
    let covered = if control & !control::POLL == control::UIH { 2 } else { frame.len() };
    let check = check(&frame[..covered]);
    frame.extend(credits);
    frame.extend_from_slice(data);
    frame.push(check);
    frame
}

impl Host {
    /// Takes streams on a channel (1 to 30)
    pub fn listen_rfcomm(&mut self, channel: u8) {
        self.rfcomm_channels.insert(channel);
    }

    pub fn stop_listening_rfcomm(&mut self, channel: u8) {
        self.rfcomm_channels.remove(&channel);
    }

    /// Data that goes out on every stream to this channel as soon as the
    /// other side opens it, in one frame with credits and whether the other
    /// side gave any or not: some headsets do that
    pub fn send_early(&mut self, channel: u8, data: &[u8]) {
        self.early_data.insert(channel, data.to_vec());
    }

    fn send_early_data(&mut self, mux: ChannelId, dlci: u8) {
        let Some(data) = self.early_data.get(&(dlci >> 1)).cloned() else { return };
        let Some(multiplexer) = self.multiplexers.get_mut(&mux) else { return };
        let initiator = multiplexer.initiator;
        let Some(stream) = multiplexer.streams.get_mut(&dlci) else { return };
        let credits = (WINDOW - stream.granted) as u8;
        stream.granted = WINDOW;
        let (id, had) = (stream.id, stream.credits);
        stream.credits = had.saturating_sub(1);
        self.send(mux, &write_frame(initiator, true, dlci, control::UIH | control::POLL, Some(credits), &data));
        self.tell(Event::EarlySent { stream: id, credits, had });
    }

    /// Opens a stream; the result is a [`Reply::Stream`]
    pub fn open_stream(&mut self, link: u16, channel: u8) -> Ticket {
        let ticket = self.tickets.new_ticket();
        let existing = self.multiplexers.iter().find(|(_, m)| m.link == link).map(|(id, _)| *id);
        let Some(mux) = existing.or_else(|| self.open_multiplexer(link)) else {
            self.fail(ticket, Failure::LinkDown);
            return ticket;
        };
        let id = StreamId(self.new_id());
        let frame_size = (self.channel_mtu(mux).min(OWN_MTU.into())).saturating_sub(OVERHEAD);
        let Some(multiplexer) = self.multiplexers.get_mut(&mux) else { return ticket };
        // Services of the side that opened the multiplexer have odd numbers
        let dlci = channel << 1 | u8::from(!multiplexer.initiator);
        if multiplexer.streams.contains_key(&dlci) {
            self.fail(ticket, Failure::Other("a stream to this service is open already".into()));
            return ticket;
        }
        let stream = Stream::new(id, true, Some(ticket), frame_size);
        multiplexer.streams.insert(dlci, stream);
        if multiplexer.up {
            self.negotiate(mux, dlci);
        }
        ticket
    }

    fn open_multiplexer(&mut self, link: u16) -> Option<ChannelId> {
        let mux = self.open_rfcomm_channel(link)?;
        self.multiplexers.insert(mux, Multiplexer::new(link, true));
        Some(mux)
    }

    /// Sends in frames, as fast as the other side takes them
    pub fn write(&mut self, stream: StreamId, data: &[u8]) {
        let Some((mux, dlci)) = self.find_stream(stream) else { return };
        let stream = self.stream(mux, dlci).expect("just found");
        for part in data.chunks(stream.frame_size.max(1)) {
            stream.waiting.push_back(part.to_vec());
        }
        self.send_waiting(mux, dlci);
    }

    pub fn close_stream(&mut self, stream: StreamId) -> Ticket {
        let ticket = self.tickets.new_ticket();
        match self.find_stream(stream) {
            None => self.done(Some(ticket)),
            Some((mux, dlci)) => {
                let stream = self.stream(mux, dlci).expect("just found");
                let (before, state) = (stream.ticket.replace(ticket), stream.state);
                stream.state = State::Closing;
                if let Some(before) = before {
                    self.fail(before, Failure::Closed);
                }
                if state == State::Negotiating {
                    self.stream_ended(mux, dlci, &Failure::Closed);
                } else {
                    self.send_control(mux, true, dlci, control::DISC);
                }
            }
        }
        ticket
    }

    /// Ends all streams on a link and the channel they share
    pub fn close_rfcomm(&mut self, link: u16) -> Ticket {
        let mux = self.multiplexers.iter_mut().find(|(_, m)| m.link == link);
        let Some((&mux, multiplexer)) = mux else {
            let ticket = self.tickets.new_ticket();
            self.done(Some(ticket));
            return ticket;
        };
        if !multiplexer.up {
            return self.close_channel(mux);
        }
        let ticket = self.tickets.new_ticket();
        self.multiplexers.get_mut(&mux).expect("found above").closing = Some(ticket);
        self.send_control(mux, true, 0, control::DISC);
        ticket
    }

    fn find_stream(&self, id: StreamId) -> Option<(ChannelId, u8)> {
        let in_mux = |(mux, m): (&ChannelId, &Multiplexer)| {
            m.streams.iter().find(|(_, s)| s.id == id).map(|(dlci, _)| (*mux, *dlci))
        };
        self.multiplexers.iter().find_map(in_mux)
    }

    fn stream(&mut self, mux: ChannelId, dlci: u8) -> Option<&mut Stream> {
        self.multiplexers.get_mut(&mux)?.streams.get_mut(&dlci)
    }

    // --- The L2CAP channel

    pub(crate) fn multiplexer_opened(&mut self, id: ChannelId, link: u16, outgoing: bool) {
        if outgoing {
            self.send_control(id, true, 0, control::SABM);
        } else {
            self.multiplexers.insert(id, Multiplexer::new(link, false));
        }
    }

    /// The channel is gone, or was not opened
    pub(crate) fn multiplexer_ended(&mut self, id: ChannelId, why: &Failure) {
        let Some(multiplexer) = self.multiplexers.get(&id) else { return };
        for dlci in multiplexer.streams.keys().copied().collect::<Vec<u8>>() {
            self.stream_ended(id, dlci, why);
        }
        let closing = self.multiplexers.remove(&id).and_then(|m| m.closing);
        self.done(closing);
    }

    fn stream_ended(&mut self, mux: ChannelId, dlci: u8, why: &Failure) {
        let Some(multiplexer) = self.multiplexers.get_mut(&mux) else { return };
        let Some(stream) = multiplexer.streams.remove(&dlci) else { return };
        if let Some(ticket) = stream.ticket {
            let result = if stream.state == State::Closing { Ok(Reply::Done) } else { Err(why.clone()) };
            self.tickets.finish(ticket, result);
        }
        if matches!(stream.state, State::Open | State::Closing) {
            self.tell(Event::StreamClosed { stream: stream.id });
        }
    }

    // --- Frames

    fn send_control(&mut self, mux: ChannelId, command: bool, dlci: u8, control: u8) {
        let Some(m) = self.multiplexers.get(&mux) else { return };
        let frame = write_frame(m.initiator, command, dlci, control | control::POLL, None, &[]);
        self.send(mux, &frame);
    }

    /// A command to the other multiplexer, or the answer to one
    fn send_command_frame(&mut self, mux: ChannelId, kind: u8, data: &[u8]) {
        let Some(m) = self.multiplexers.get(&mux) else { return };
        let data = [&[kind, (data.len() as u8) << 1 | 1], data].concat();
        let frame = write_frame(m.initiator, true, 0, control::UIH, None, &data);
        self.send(mux, &frame);
    }

    fn send_waiting(&mut self, mux: ChannelId, dlci: u8) {
        loop {
            let Some(multiplexer) = self.multiplexers.get_mut(&mux) else { return };
            let initiator = multiplexer.initiator;
            let Some(stream) = multiplexer.streams.get_mut(&dlci) else { return };
            if stream.state != State::Open || stream.credits == 0 {
                return;
            }
            let Some(data) = stream.waiting.pop_front() else { return };
            stream.credits -= 1;
            self.send(mux, &write_frame(initiator, true, dlci, control::UIH, None, &data));
        }
    }

    /// Lets the other side go on sending
    fn grant(&mut self, mux: ChannelId, dlci: u8) {
        let Some(multiplexer) = self.multiplexers.get_mut(&mux) else { return };
        let initiator = multiplexer.initiator;
        let Some(stream) = multiplexer.streams.get_mut(&dlci) else { return };
        if stream.state == State::Open && stream.granted <= WINDOW / 2 {
            let more = WINDOW - stream.granted;
            stream.granted = WINDOW;
            let control = control::UIH | control::POLL;
            self.send(mux, &write_frame(initiator, true, dlci, control, Some(more as u8), &[]));
        }
    }

    pub(crate) fn on_rfcomm_frame(&mut self, mux: ChannelId, bytes: &[u8]) {
        let Some(frame) = read_frame(bytes) else {
            self.tell(Event::Problem("a broken RFCOMM frame came".into()));
            return;
        };
        let dlci = frame.dlci;
        match frame.control {
            control::SABM if dlci == 0 => {
                if let Some(m) = self.multiplexers.get_mut(&mux) {
                    m.up = true;
                }
                self.send_control(mux, false, 0, control::UA);
            }
            control::SABM => self.on_stream_request(mux, dlci),
            control::UA if dlci == 0 => self.on_multiplexer_answer(mux),
            control::UA => match self.stream(mux, dlci).map(|s| (s.state, s)) {
                Some((State::Connecting, stream)) => {
                    stream.state = State::Starting;
                    self.send_modem_status(mux, dlci);
                }
                Some((State::Closing, _)) => self.stream_ended(mux, dlci, &Failure::Closed),
                _ => {}
            },
            control::DM if dlci != 0 => {
                self.stream_ended(mux, dlci, &Failure::Other("the other side has no such service".into()));
            }
            control::DM => _ = self.close_channel(mux),
            control::DISC => {
                self.send_control(mux, false, dlci, control::UA);
                // The side that opened the multiplexer closes the channel
                if dlci != 0 {
                    self.stream_ended(mux, dlci, &Failure::Closed);
                }
            }
            control::UIH if dlci == 0 => self.on_command_frame(mux, frame.data),
            control::UIH => self.on_stream_data(mux, dlci, frame.credits, frame.data),
            _ => {}
        }
    }

    fn on_stream_data(&mut self, mux: ChannelId, dlci: u8, credits: u32, data: &[u8]) {
        // Data says as well that the other side is ready
        self.started(mux, dlci);
        let Some(stream) = self.stream(mux, dlci) else { return };
        stream.credits += credits;
        let (id, overrun) = (stream.id, !data.is_empty() && stream.granted == 0);
        if !data.is_empty() {
            stream.granted = stream.granted.saturating_sub(1);
            if overrun {
                self.tell(Event::Problem("RFCOMM data came without a credit".into()));
            }
            self.tell(Event::StreamData { stream: id, data: data.to_vec() });
            self.grant(mux, dlci);
        }
        self.send_waiting(mux, dlci);
    }

    /// The multiplexer's SABM or DISC was taken
    fn on_multiplexer_answer(&mut self, mux: ChannelId) {
        let mtu = self.channel_mtu(mux);
        let Some(m) = self.multiplexers.get_mut(&mux) else { return };
        if m.closing.is_some() {
            self.close_channel(mux);
            return;
        }
        m.up = true;
        for stream in m.streams.values_mut() {
            stream.frame_size = mtu.min(OWN_MTU.into()).saturating_sub(OVERHEAD);
        }
        for dlci in m.streams.keys().copied().collect::<Vec<u8>>() {
            self.negotiate(mux, dlci);
        }
    }

    // --- Opening a stream

    fn negotiate(&mut self, mux: ChannelId, dlci: u8) {
        let Some(stream) = self.stream(mux, dlci) else { return };
        stream.granted = FIRST_CREDITS.into();
        let parameters = parameters(dlci, 0xF0, stream.frame_size);
        self.send_command_frame(mux, command::PARAMETERS | command::IS_COMMAND, &parameters);
    }

    /// The other side opens a stream it settled the parameters of
    fn on_stream_request(&mut self, mux: ChannelId, dlci: u8) {
        let mtu = self.channel_mtu(mux);
        if !self.accepts(mux, dlci) {
            self.send_control(mux, false, dlci, control::DM);
            return;
        }
        let id = StreamId(self.new_id());
        let Some(m) = self.multiplexers.get_mut(&mux) else { return };
        // Without parameters: the frame size of the specification
        let frame_size = mtu.saturating_sub(OVERHEAD).min(127);
        let stream = m.streams.entry(dlci).or_insert_with(|| Stream::new(id, false, None, frame_size));
        stream.state = State::Starting;
        self.send_control(mux, false, dlci, control::UA);
        self.send_modem_status(mux, dlci);
        self.send_early_data(mux, dlci);
    }

    /// Whether a DLCI stands for a service of this side that is offered
    fn accepts(&self, mux: ChannelId, dlci: u8) -> bool {
        let own = self.multiplexers.get(&mux).map(|m| u8::from(m.initiator));
        own == Some(dlci & 1) && self.rfcomm_channels.contains(&(dlci >> 1))
    }

    fn send_modem_status(&mut self, mux: ChannelId, dlci: u8) {
        self.send_command_frame(mux, command::MODEM_STATUS | command::IS_COMMAND, &[dlci << 2 | 3, READY]);
    }

    fn on_command_frame(&mut self, mux: ChannelId, data: &[u8]) {
        let [kind, _length, value @ ..] = data else { return };
        let is_command = kind & command::IS_COMMAND != 0;
        let kind = kind & !command::IS_COMMAND;
        match (kind, value) {
            (command::PARAMETERS, &[dlci, flow, _, _, low, high, _, credits]) => {
                let (dlci, size) = (dlci & 0x3F, usize::from(u16::from_le_bytes([low, high])));
                self.on_parameters(mux, is_command, dlci, flow, size, credits & 7);
            }
            (command::MODEM_STATUS, &[address, ..]) => {
                if is_command {
                    self.send_command_frame(mux, kind, value);
                } else {
                    // The other side is ready too
                    self.started(mux, address >> 2);
                }
            }
            (command::TEST | command::PORT | command::LINE_STATUS, _) => {
                if is_command {
                    self.send_command_frame(mux, kind, value);
                }
            }
            _ if is_command => self.send_command_frame(mux, command::NOT_SUPPORTED, &data[..1]),
            _ => {}
        }
    }

    fn on_parameters(&mut self, mux: ChannelId, is_command: bool, dlci: u8, flow: u8, size: usize, credits: u8) {
        let most = self.channel_mtu(mux).min(OWN_MTU.into()).saturating_sub(OVERHEAD);
        if !is_command {
            let Some(stream) = self.stream(mux, dlci).filter(|s| s.state == State::Negotiating) else { return };
            stream.frame_size = size.min(stream.frame_size);
            stream.credits = credits.into();
            stream.state = State::Connecting;
            if flow != 0xE0 {
                self.tell(Event::Problem("the other side has no credit based flow control".into()));
            }
            self.send_control(mux, true, dlci, control::SABM);
            return;
        }
        if !self.accepts(mux, dlci) {
            self.send_control(mux, false, dlci, control::DM);
            return;
        }
        let id = StreamId(self.new_id());
        let frame_size = size.min(most);
        let Some(m) = self.multiplexers.get_mut(&mux) else { return };
        let stream = m.streams.entry(dlci).or_insert_with(|| Stream::new(id, false, None, frame_size));
        stream.frame_size = frame_size;
        stream.credits = credits.into();
        stream.granted = FIRST_CREDITS.into();
        if stream.state == State::Negotiating {
            stream.state = State::Connecting;
        }
        self.send_command_frame(mux, command::PARAMETERS, &parameters(dlci, 0xE0, frame_size));
    }

    fn started(&mut self, mux: ChannelId, dlci: u8) {
        let Some(link) = self.multiplexers.get(&mux).and_then(|m| self.link(m.link)) else { return };
        let Some(stream) = self.stream(mux, dlci).filter(|s| s.state == State::Starting) else { return };
        stream.state = State::Open;
        let (id, ticket, outgoing) = (stream.id, stream.ticket.take(), stream.outgoing);
        if let Some(ticket) = ticket {
            self.tickets.finish(ticket, Ok(Reply::Stream(id)));
        }
        if !outgoing {
            self.tell(Event::StreamOpened { link, stream: id, channel: dlci >> 1 });
        }
        self.grant(mux, dlci);
        self.send_waiting(mux, dlci);
    }
}

fn parameters(dlci: u8, flow: u8, frame_size: usize) -> [u8; 8] {
    let [low, high] = (frame_size as u16).to_le_bytes();
    [dlci, flow, 7, 0, low, high, 0, FIRST_CREDITS]
}

impl Multiplexer {
    fn new(link: u16, initiator: bool) -> Multiplexer {
        Multiplexer { link, initiator, up: false, streams: BTreeMap::new(), closing: None }
    }
}

impl Stream {
    fn new(id: StreamId, outgoing: bool, ticket: Option<Ticket>, frame_size: usize) -> Stream {
        Stream {
            id,
            outgoing,
            state: State::Negotiating,
            ticket,
            frame_size,
            credits: 0,
            granted: 0,
            waiting: VecDeque::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Frames as published in many captures: SABM and UA for DLCI 0
    #[test]
    fn frames_have_the_right_check() {
        assert_eq!(write_frame(true, true, 0, 0x3F, None, &[]), [0x03, 0x3F, 0x01, 0x1C]);
        assert_eq!(write_frame(false, false, 0, 0x73, None, &[]), [0x03, 0x73, 0x01, 0xD7]);
    }

    #[test]
    fn frames_survive_the_way() {
        for length in [0, 1, 127, 128, 1000] {
            let data = vec![0x5A; length];
            let bytes = write_frame(true, true, 9, control::UIH | control::POLL, Some(33), &data);
            let frame = read_frame(&bytes).unwrap();
            assert_eq!((frame.dlci, frame.control, frame.credits), (9, control::UIH, 33));
            assert_eq!(frame.data, data);
        }
        let mut broken = write_frame(true, true, 9, control::UIH, None, b"text");
        broken[0] ^= 4;
        assert!(read_frame(&broken).is_none());
        assert!(read_frame(&[0x03, 0x3F]).is_none());
    }
}
