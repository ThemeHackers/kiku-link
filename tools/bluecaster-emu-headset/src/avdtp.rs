//! One side of the AVDTP signalling channel (AVDTP 1.3): it lists its
//! endpoints, takes a configuration, and opens, starts and ends the stream as
//! the other side asks. It can ask the other side, too ([`Session::ask`]). No
//! Bluetooth here: messages in, [`Step`]s out.

use crate::codecs::{Codec, SBC_DUAL_CHANNEL};

/// The signal identifiers (8.5)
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

/// Error codes (8.20.6.2)
mod error {
    pub const BAD_LENGTH: u8 = 0x11;
    pub const BAD_ENDPOINT: u8 = 0x12;
    pub const IN_USE: u8 = 0x13;
    pub const NOT_IN_USE: u8 = 0x14;
    pub const BAD_CATEGORY: u8 = 0x17;
    pub const NOT_SUPPORTED: u8 = 0x19;
    pub const INVALID_CAPABILITIES: u8 = 0x1A;
    pub const UNSUPPORTED_CONFIGURATION: u8 = 0x29;
    pub const BAD_STATE: u8 = 0x31;
}

/// Service categories (8.21)
mod category {
    pub const MEDIA_TRANSPORT: u8 = 1;
    pub const MEDIA_CODEC: u8 = 7;
    pub const DELAY_REPORTING: u8 = 8;
}

/// Message types (8.4.3)
mod message {
    pub const COMMAND: u8 = 0;
    pub const GENERAL_REJECT: u8 = 1;
    pub const ACCEPT: u8 = 2;
    pub const REJECT: u8 = 3;
}

/// Packet types (8.4.2)
mod packet {
    pub const SINGLE: u8 = 0;
    pub const START: u8 = 1;
    pub const CONTINUE: u8 = 2;
    pub const END: u8 = 3;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Idle,
    Configured,
    Open,
    Streaming,
}

/// A stream endpoint: one codec
#[derive(Debug, Clone)]
pub struct Endpoint {
    /// None: a codec nobody knows
    pub codec: Option<Codec>,
    /// The media codec capability
    pub capability: Vec<u8>,
    /// Another device streams to it
    pub taken: bool,
    pub reports_delay: bool,
    /// A configuration with SBC's dual channel is refused
    pub refuses_dual_channel: bool,
    pub state: State,
    /// The delay of the stream in force was reported
    pub delay_reported: bool,
    /// The services of the configuration in force, as they came
    configuration: Vec<u8>,
    /// The other side's endpoint
    source: u8,
}

impl Endpoint {
    pub fn new(codec: Option<Codec>, capability: Vec<u8>) -> Endpoint {
        Endpoint {
            codec,
            capability,
            taken: false,
            reports_delay: false,
            refuses_dual_channel: false,
            state: State::Idle,
            delay_reported: false,
            configuration: Vec::new(),
            source: 0,
        }
    }

    /// All services of the configuration in force
    pub fn configuration(&self) -> &[u8] {
        &self.configuration
    }

    /// The media codec in the configuration in force
    pub fn configured_codec(&self) -> Option<&[u8]> {
        find(&self.configuration, category::MEDIA_CODEC)
    }
}

/// What a message leads to, in this order
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// A packet for the signalling channel
    Send(Vec<u8>),
    /// The endpoint with this index went into this state
    Changed(usize, State),
    /// An endpoint got a configuration it does not list (its index)
    Unlisted(usize),
    /// A configuration with SBC's dual channel was refused
    DualChannelRefused,
    /// The other side answered a delay report: whether it took it
    DelayReported(bool),
    /// The answer to the command of [`Session::ask`] with this label
    Answered(u8, Answer),
    /// A command to take was answered: its signal
    Taken(u8),
    /// A DISCOVER nobody sent was rejected
    StrayReject,
}

/// What the other side says to a command: what it tells, or its error
pub type Answer = Result<Vec<u8>, Vec<u8>>;

pub struct Session {
    pub endpoints: Vec<Endpoint>,
    /// The longest packet the other side takes
    mtu: usize,
    label: u8,
    /// A message of which more packets are to come: its header, the signal,
    /// and the parameters so far
    partial: Option<(u8, u8, Vec<u8>)>,
    /// Before OPEN is accepted, a DISCOVER is rejected under its label
    pub stray_reject: bool,
}

/// The services in a list: category and value. None: a length is wrong
fn services(mut list: &[u8]) -> Option<Vec<(u8, &[u8])>> {
    let mut found = Vec::new();
    while let [category, length, rest @ ..] = list {
        let (value, after) = rest.split_at_checked((*length).into())?;
        found.push((*category, value));
        list = after;
    }
    list.is_empty().then_some(found)
}

fn find(list: &[u8], wanted: u8) -> Option<&[u8]> {
    services(list)?.into_iter().find(|(category, _)| *category == wanted).map(|(_, value)| value)
}

fn service(category: u8, value: &[u8]) -> Vec<u8> {
    [&[category, value.len() as u8], value].concat()
}

/// Whether this packet is the other side's DISCOVER
pub fn is_discover(packet: &[u8]) -> bool {
    matches!(packet, [header, signal, ..] if header & 0x0F == 0 && signal & 0x3F == signal::DISCOVER)
}

/// The number of an endpoint, and whether it is a sink, for each that DISCOVER
/// told of
pub fn endpoints(told: &[u8]) -> Vec<(u8, bool)> {
    told.as_chunks().0.iter().map(|[first, second]| (first >> 2, second & 1 << 3 != 0)).collect()
}

/// The media codec in what an endpoint can do
pub fn codec_of(capabilities: &[u8]) -> Option<&[u8]> {
    find(capabilities, category::MEDIA_CODEC)
}

/// The services of a plain stream with this media codec configuration
pub fn plain_configuration(codec: &[u8]) -> Vec<u8> {
    [service(category::MEDIA_TRANSPORT, &[]), service(category::MEDIA_CODEC, codec)].concat()
}

impl Session {
    pub fn new(endpoints: Vec<Endpoint>, mtu: usize) -> Session {
        Session { endpoints, mtu, label: 0, partial: None, stray_reject: false }
    }

    /// The endpoint whose stream waits for its media channel, or has it
    pub fn active(&self) -> Option<usize> {
        self.endpoints.iter().position(|e| matches!(e.state, State::Open | State::Streaming))
    }

    /// Its number in messages: counted from 1
    fn number(index: usize) -> u8 {
        index as u8 + 1
    }

    fn index(&self, number: u8) -> Result<usize, u8> {
        let index = usize::from(number >> 2).checked_sub(1).filter(|i| *i < self.endpoints.len());
        index.ok_or(error::BAD_ENDPOINT)
    }

    /// The packets of a message
    fn packets(&self, label: u8, kind: u8, signal: u8, parameters: &[u8]) -> Vec<Step> {
        let header = |packet: u8| label << 4 | packet << 2 | kind;
        if parameters.len() + 2 <= self.mtu {
            return vec![Step::Send([&[header(packet::SINGLE), signal], parameters].concat())];
        }
        let (first, rest) = parameters.split_at(self.mtu - 3);
        let chunks: Vec<&[u8]> = rest.chunks(self.mtu - 1).collect();
        let count = chunks.len() as u8 + 1;
        let mut steps = vec![Step::Send([&[header(packet::START), count, signal], first].concat())];
        for (i, chunk) in chunks.iter().enumerate() {
            let kind = if i + 1 == chunks.len() { packet::END } else { packet::CONTINUE };
            steps.push(Step::Send([&[header(kind)], *chunk].concat()));
        }
        steps
    }

    /// A command to the other side: its label and its packets
    pub fn ask(&mut self, signal: u8, parameters: &[u8]) -> (u8, Vec<Step>) {
        self.label = (self.label + 1) & 0x0F;
        (self.label, self.packets(self.label, message::COMMAND, signal, parameters))
    }

    /// Reports the delay of an endpoint's stream, in 1/10 ms (8.19)
    pub fn report_delay(&mut self, index: usize, delay: u16) -> Vec<Step> {
        let [high, low] = delay.to_be_bytes();
        let source = self.endpoints[index].source << 2;
        self.ask(signal::DELAY_REPORT, &[source, high, low]).1
    }

    /// The other side took this configuration for its endpoint `source`
    pub fn configured(&mut self, index: usize, source: u8, configuration: &[u8]) {
        let endpoint = &mut self.endpoints[index];
        (endpoint.source, endpoint.configuration) = (source, configuration.to_vec());
        endpoint.state = State::Configured;
    }

    /// The other side accepted OPEN for this endpoint
    pub fn opened(&mut self, index: usize) {
        self.endpoints[index].state = State::Open;
    }

    /// Takes a packet of the signalling channel
    pub fn on_packet(&mut self, bytes: &[u8]) -> Vec<Step> {
        let Some((&header, rest)) = bytes.split_first() else { return Vec::new() };
        let (signal, parameters) = match (header >> 2 & 3, rest) {
            (packet::SINGLE, [signal, parameters @ ..]) => {
                self.partial = None;
                (*signal, parameters.to_vec())
            }
            (packet::START, [_count, signal, parameters @ ..]) => {
                self.partial = Some((header, *signal, parameters.to_vec()));
                return Vec::new();
            }
            (kind @ (packet::CONTINUE | packet::END), more) => {
                // Of the same message: label and type are the same
                let same = |(first, _, _): &mut (u8, u8, Vec<u8>)| (*first ^ header) & 0xF3 == 0;
                let Some((first, signal, mut parameters)) = self.partial.take_if(same) else { return Vec::new() };
                parameters.extend_from_slice(more);
                if kind == packet::CONTINUE {
                    self.partial = Some((first, signal, parameters));
                    return Vec::new();
                }
                (signal, parameters)
            }
            _ => return Vec::new(),
        };
        let (label, signal) = (header >> 4, signal & 0x3F);
        match header & 3 {
            message::COMMAND => self.on_command(label, signal, &parameters),
            answer if signal == signal::DELAY_REPORT => vec![Step::DelayReported(answer == message::ACCEPT)],
            message::ACCEPT => vec![Step::Answered(label, Ok(parameters))],
            _ => vec![Step::Answered(label, Err(parameters))],
        }
    }

    fn on_command(&mut self, label: u8, signal: u8, parameters: &[u8]) -> Vec<Step> {
        let mut changes = Vec::new();
        let answer = match signal {
            signal::DISCOVER => Ok(self.discovered()),
            signal::GET_CAPABILITIES | signal::GET_ALL_CAPABILITIES => self
                .one(parameters)
                .map_err(|e| vec![e])
                .map(|i| self.capabilities(i, signal == signal::GET_ALL_CAPABILITIES)),
            signal::SET_CONFIGURATION => self.set_configuration(parameters, &mut changes).map(|()| Vec::new()),
            signal::GET_CONFIGURATION => {
                self.one(parameters).map_err(|e| vec![e]).and_then(|i| match self.endpoints[i].state {
                    State::Idle => Err(vec![error::BAD_STATE]),
                    _ => Ok(self.endpoints[i].configuration.clone()),
                })
            }
            signal::RECONFIGURE => self.reconfigure(parameters, &mut changes).map(|()| Vec::new()),
            signal::OPEN => self.change(parameters, &[State::Configured], State::Open, &mut changes),
            signal::CLOSE => self.change(parameters, &[State::Open, State::Streaming], State::Idle, &mut changes),
            signal::START => self.change_all(parameters, State::Open, State::Streaming, &mut changes),
            signal::SUSPEND => self.change_all(parameters, State::Streaming, State::Open, &mut changes),
            signal::ABORT => match self.one(parameters) {
                Ok(index) => {
                    self.set_state(index, State::Idle, &mut changes);
                    Ok(Vec::new())
                }
                // It gets no answer (8.16.2)
                Err(_) => return Vec::new(),
            },
            signal::SECURITY_CONTROL => Err(vec![error::NOT_SUPPORTED]),
            signal::DELAY_REPORT => Err(vec![error::NOT_SUPPORTED]),
            _ => return self.packets(label, message::GENERAL_REJECT, signal, &[]),
        };
        let mut steps = Vec::new();
        match answer {
            Ok(parameters) => {
                if self.stray_reject && signal == signal::OPEN {
                    steps.extend(self.packets(label, message::REJECT, signal::DISCOVER, &[error::BAD_STATE]));
                    steps.push(Step::StrayReject);
                }
                steps.extend(self.packets(label, message::ACCEPT, signal, &parameters));
                changes.push(Step::Taken(signal));
            }
            Err(parameters) => steps.extend(self.packets(label, message::REJECT, signal, &parameters)),
        }
        steps.extend(changes);
        steps
    }

    /// The endpoint a command with nothing else is about
    fn one(&self, parameters: &[u8]) -> Result<usize, u8> {
        match parameters {
            [number] => self.index(*number),
            _ => Err(error::BAD_LENGTH),
        }
    }

    fn discovered(&self) -> Vec<u8> {
        const AUDIO_SINK: u8 = 1 << 3;
        let entry = |(i, e): (usize, &Endpoint)| {
            let in_use = e.taken || e.state != State::Idle;
            [Session::number(i) << 2 | u8::from(in_use) << 1, AUDIO_SINK]
        };
        self.endpoints.iter().enumerate().flat_map(entry).collect()
    }

    fn capabilities(&self, index: usize, all: bool) -> Vec<u8> {
        let endpoint = &self.endpoints[index];
        let mut list = service(category::MEDIA_TRANSPORT, &[]);
        list.extend(service(category::MEDIA_CODEC, &endpoint.capability));
        // Sources from before AVDTP 1.3 do not know it (8.8)
        if all && endpoint.reports_delay {
            list.extend(service(category::DELAY_REPORTING, &[]));
        }
        list
    }

    fn set_state(&mut self, index: usize, state: State, changes: &mut Vec<Step>) {
        let endpoint = &mut self.endpoints[index];
        endpoint.state = state;
        endpoint.delay_reported &= state != State::Idle;
        changes.push(Step::Changed(index, state));
    }

    /// Why a configuration is refused: the category it is about, and an error
    fn check_codec(&self, index: usize, codec: &[u8], changes: &mut Vec<Step>) -> Result<(), Vec<u8>> {
        let endpoint = &self.endpoints[index];
        if codec.len() < 2 {
            return Err(vec![category::MEDIA_CODEC, error::INVALID_CAPABILITIES]);
        }
        let given = Codec::of(codec);
        let dual_channel = given == Some(Codec::Sbc) && codec.get(2).is_some_and(|b| b & 0x0F == SBC_DUAL_CHANNEL);
        if endpoint.refuses_dual_channel && dual_channel {
            changes.push(Step::DualChannelRefused);
            return Err(vec![category::MEDIA_CODEC, error::UNSUPPORTED_CONFIGURATION]);
        }
        // BlueCaster can be told to use a codec that is not listed: taken,
        // as some headphones do
        if given.is_none() || given != endpoint.codec {
            changes.push(Step::Unlisted(index));
        }
        Ok(())
    }

    fn set_configuration(&mut self, parameters: &[u8], changes: &mut Vec<Step>) -> Result<(), Vec<u8>> {
        let whole = |error| vec![0, error];
        let [own, source, list @ ..] = parameters else { return Err(whole(error::BAD_LENGTH)) };
        let index = self.index(*own).map_err(whole)?;
        if self.endpoints[index].state != State::Idle || self.endpoints[index].taken {
            return Err(whole(error::IN_USE));
        }
        let listed = services(list).ok_or(whole(error::BAD_LENGTH))?;
        if let Some((category, _)) = listed.iter().find(|(c, _)| !(1..=category::DELAY_REPORTING).contains(c)) {
            return Err(vec![*category, error::BAD_CATEGORY]);
        }
        if !listed.iter().any(|(c, _)| *c == category::MEDIA_TRANSPORT) {
            return Err(vec![category::MEDIA_TRANSPORT, error::INVALID_CAPABILITIES]);
        }
        let codec = find(list, category::MEDIA_CODEC);
        self.check_codec(index, codec.unwrap_or_default(), changes)?;
        let endpoint = &mut self.endpoints[index];
        (endpoint.source, endpoint.configuration) = (source >> 2, list.to_vec());
        self.set_state(index, State::Configured, changes);
        Ok(())
    }

    /// Only the codec's settings may change (8.11)
    fn reconfigure(&mut self, parameters: &[u8], changes: &mut Vec<Step>) -> Result<(), Vec<u8>> {
        let whole = |error| vec![0, error];
        let [own, list @ ..] = parameters else { return Err(whole(error::BAD_LENGTH)) };
        let index = self.index(*own).map_err(whole)?;
        if self.endpoints[index].state != State::Open {
            return Err(whole(error::BAD_STATE));
        }
        let listed = services(list).ok_or(whole(error::BAD_LENGTH))?;
        if let Some((category, _)) = listed.iter().find(|(c, _)| *c != category::MEDIA_CODEC) {
            return Err(vec![*category, error::INVALID_CAPABILITIES]);
        }
        let codec = find(list, category::MEDIA_CODEC).unwrap_or_default().to_vec();
        self.check_codec(index, &codec, changes)?;
        let endpoint = &mut self.endpoints[index];
        let kept = services(&endpoint.configuration).unwrap_or_default();
        let kept = kept.into_iter().filter(|(c, _)| *c != category::MEDIA_CODEC);
        let mut configuration: Vec<u8> = kept.flat_map(|(c, value)| service(c, value)).collect();
        configuration.extend(service(category::MEDIA_CODEC, &codec));
        endpoint.configuration = configuration;
        self.set_state(index, State::Open, changes);
        Ok(())
    }

    fn change(
        &mut self,
        parameters: &[u8],
        from: &[State],
        to: State,
        changes: &mut Vec<Step>,
    ) -> Result<Vec<u8>, Vec<u8>> {
        let index = self.one(parameters).map_err(|e| vec![e])?;
        if !from.contains(&self.endpoints[index].state) {
            return Err(vec![error::BAD_STATE]);
        }
        self.set_state(index, to, changes);
        Ok(Vec::new())
    }

    /// For a list of endpoints: all of them, or none
    fn change_all(
        &mut self,
        parameters: &[u8],
        from: State,
        to: State,
        changes: &mut Vec<Step>,
    ) -> Result<Vec<u8>, Vec<u8>> {
        if parameters.is_empty() {
            return Err(vec![0, error::BAD_LENGTH]);
        }
        let mut indexes = Vec::new();
        for number in parameters {
            let index = self.index(*number).map_err(|e| vec![*number, e])?;
            match self.endpoints[index].state {
                state if state == from => indexes.push(index),
                State::Idle => return Err(vec![*number, error::NOT_IN_USE]),
                _ => return Err(vec![*number, error::BAD_STATE]),
            }
        }
        for index in indexes {
            self.set_state(index, to, changes);
        }
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codecs::{capability, unknown};
    use crate::description::Description;

    fn session(mtu: usize) -> Session {
        let endpoint = |codec| Endpoint::new(Some(codec), capability(codec, &Description::default(), false));
        let mut endpoints = vec![Endpoint::new(None, unknown()), endpoint(Codec::Sbc), endpoint(Codec::Aac)];
        endpoints[1].refuses_dual_channel = true;
        endpoints[1].reports_delay = true;
        endpoints[2].taken = true;
        Session::new(endpoints, mtu)
    }

    /// The answer to a command, header first, and what changed
    fn say(session: &mut Session, signal: u8, parameters: &[u8]) -> (Vec<u8>, Vec<Step>) {
        let mut steps = session.on_packet(&[&[0x50, signal], parameters].concat());
        let Step::Send(answer) = steps.remove(0) else { panic!("{steps:?}") };
        steps.retain(|s| *s != Step::Taken(signal));
        assert_eq!((answer[0] & 0xFC, answer[1]), (0x50, signal), "{answer:?}");
        ([&[answer[0] & 3], &answer[2..]].concat(), steps)
    }

    const SBC: [u8; 6] = [0, 0, 0x21, 0x15, 2, 53];

    fn configuration(codec: &[u8]) -> Vec<u8> {
        [&[2 << 2, 9 << 2][..], &service(1, &[]), &service(7, codec)].concat()
    }

    #[test]
    fn a_stream_is_set_up_and_ended() {
        let mut s = session(100);
        assert_eq!(say(&mut s, 1, &[]).0, [2, 4, 8, 8, 8, 14, 8]);
        assert_eq!(say(&mut s, 2, &[8]).0, [2, 1, 0, 7, 6, 0, 0, 0x3F, 0xFF, 2, 53]);
        assert_eq!(say(&mut s, 12, &[8]).0, [2, 1, 0, 7, 6, 0, 0, 0x3F, 0xFF, 2, 53, 8, 0]);
        assert_eq!(say(&mut s, 3, &configuration(&SBC)), (vec![2], vec![Step::Changed(1, State::Configured)]));
        assert_eq!(s.endpoints[1].configured_codec(), Some(&SBC[..]));
        assert_eq!(say(&mut s, 1, &[]).0[3], 10, "in use now");
        assert_eq!(say(&mut s, 6, &[8]), (vec![2], vec![Step::Changed(1, State::Open)]));
        assert_eq!(s.active(), Some(1));
        let other = [0, 0, 0x11, 0x15, 2, 40];
        let settings = [&[8][..], &service(7, &other)].concat();
        assert_eq!(say(&mut s, 5, &settings).0, [2]);
        assert_eq!(say(&mut s, 4, &[8]).0, [&[2, 1, 0, 7, 6][..], &other].concat());
        assert_eq!(say(&mut s, 7, &[8]), (vec![2], vec![Step::Changed(1, State::Streaming)]));
        assert_eq!(s.report_delay(1, 1500), [Step::Send(vec![0x10, 13, 9 << 2, 5, 0xDC])]);
        assert_eq!(s.on_packet(&[0x12, 13]), [Step::DelayReported(true)]);
        assert_eq!(say(&mut s, 9, &[8]), (vec![2], vec![Step::Changed(1, State::Open)]));
        assert_eq!(say(&mut s, 8, &[8]), (vec![2], vec![Step::Changed(1, State::Idle)]));
        assert_eq!(s.active(), None);
    }

    #[test]
    fn what_is_wrong_is_refused() {
        let mut s = session(100);
        let refused = |s: &mut Session, signal, parameters: &[u8]| {
            let (answer, steps) = say(s, signal, parameters);
            assert!(!steps.iter().any(|s| matches!(s, Step::Changed(..))) && answer[0] == 3, "{answer:?} {steps:?}");
            answer[1..].to_vec()
        };
        assert_eq!(refused(&mut s, 2, &[4 << 2]), [error::BAD_ENDPOINT]);
        assert_eq!(refused(&mut s, 2, &[0]), [error::BAD_ENDPOINT]);
        assert_eq!(refused(&mut s, 6, &[8]), [error::BAD_STATE]);
        assert_eq!(refused(&mut s, 7, &[8]), [8, error::NOT_IN_USE]);
        let dual = [0, 0, 0x24, 0x15, 2, 40];
        assert_eq!(refused(&mut s, 3, &configuration(&dual)), [7, error::UNSUPPORTED_CONFIGURATION]);
        assert_eq!(refused(&mut s, 3, &[8, 4, 7, 0]), [1, error::INVALID_CAPABILITIES]);
        assert_eq!(refused(&mut s, 3, &[8, 4, 1, 9]), [0, error::BAD_LENGTH]);
        assert_eq!(refused(&mut s, 3, &[8, 4, 1, 0, 9, 0]), [9, error::BAD_CATEGORY]);
        assert_eq!(refused(&mut s, 3, &[12, 4, 1, 0]), [0, error::IN_USE]);
        say(&mut s, 3, &configuration(&SBC));
        assert_eq!(refused(&mut s, 3, &configuration(&SBC)), [0, error::IN_USE]);
        assert_eq!(refused(&mut s, 5, &[8, 7, 0]), [0, error::BAD_STATE]);
        // Abort: from any state, and silence for an endpoint there is not
        assert_eq!(say(&mut s, 10, &[8]).1, [Step::Changed(1, State::Idle)]);
        assert_eq!(s.on_packet(&[0, 10, 60]), []);
        assert_eq!(s.on_packet(&[0x30, 0x3E]), [Step::Send(vec![0x31, 0x3E])]);
    }

    #[test]
    fn it_can_ask_the_other_side() {
        let (mut s, mut other) = (session(100), session(100));
        let mut ask = |signal, parameters: &[u8]| {
            let (label, steps) = s.ask(signal, parameters);
            let [Step::Send(command)] = &steps[..] else { panic!("{steps:?}") };
            let Step::Send(answer) = other.on_packet(command).remove(0) else { panic!("no answer") };
            let answered = s.on_packet(&answer);
            let [Step::Answered(of, answer)] = &answered[..] else { panic!("{answered:?}") };
            assert_eq!(*of, label);
            answer.clone()
        };
        let told = ask(signal::DISCOVER, &[]).unwrap();
        assert_eq!(endpoints(&told), [(1, true), (2, true), (3, true)]);
        let told = ask(signal::GET_ALL_CAPABILITIES, &[2 << 2]).unwrap();
        assert_eq!(codec_of(&told).and_then(Codec::of), Some(Codec::Sbc));
        assert_eq!(ask(signal::OPEN, &[2 << 2]), Err(vec![error::BAD_STATE]));
        let configuration = plain_configuration(&SBC);
        assert_eq!(ask(signal::SET_CONFIGURATION, &[&[2 << 2, 2 << 2][..], &configuration].concat()), Ok(vec![]));
        s.configured(1, 2, &configuration);
        s.opened(1);
        assert_eq!((s.active(), s.endpoints[1].configured_codec()), (Some(1), Some(&SBC[..])));
    }

    #[test]
    fn a_stray_reject_comes_before_the_open() {
        let mut s = session(100);
        s.stray_reject = true;
        say(&mut s, 3, &configuration(&SBC));
        let steps = s.on_packet(&[0x70, 6, 8]);
        let sent = [Step::Send(vec![0x73, 1, 0x31]), Step::StrayReject, Step::Send(vec![0x72, 6])];
        assert_eq!(steps[..3], sent);
    }

    #[test]
    fn a_discover_is_known() {
        assert!(is_discover(&[0x50, 1]));
        assert!(!is_discover(&[0x52, 1]) && !is_discover(&[0x50, 2]) && !is_discover(&[]));
    }

    #[test]
    fn another_codec_than_listed_is_told() {
        let mut s = session(100);
        let ldac = capability(Codec::Ldac, &Description::default(), false);
        let (answer, steps) = say(&mut s, 3, &configuration(&ldac));
        assert_eq!((answer, &steps[0]), (vec![2], &Step::Unlisted(1)));
    }

    #[test]
    fn long_messages_are_cut() {
        let mut s = session(8);
        let steps = s.on_packet(&[0x50, 2, 8]);
        let sent: Vec<&Vec<u8>> =
            steps.iter().filter_map(|s| if let Step::Send(p) = s { Some(p) } else { None }).collect();
        assert_eq!(sent, [&vec![0x56, 2, 2, 1, 0, 7, 6, 0], &vec![0x5E, 0, 0x3F, 0xFF, 2, 53]]);
        let message = configuration(&SBC);
        assert_eq!(s.on_packet(&[&[0x54, 3, 3], &message[..4]].concat()), []);
        assert_eq!(s.on_packet(&[&[0x58], &message[4..6]].concat()), []);
        let done = s.on_packet(&[&[0x5C], &message[6..]].concat());
        assert_eq!(done, [Step::Send(vec![0x52, 3]), Step::Changed(1, State::Configured), Step::Taken(3)]);
        assert_eq!(s.on_packet(&[0x5C, 1]), [], "the end of nothing");
    }
}
