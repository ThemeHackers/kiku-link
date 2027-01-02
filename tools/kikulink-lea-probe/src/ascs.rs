//! The Audio Stream Control Service (ASCS 1.0) of the probe: it agrees to
//! whatever is allowed, whatever the codec. No host is needed here: what is to
//! be done comes back as a list.

/// The states of an endpoint (4.1, table 4.2)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum State {
    Idle = 0,
    CodecConfigured = 1,
    QosConfigured = 2,
    Enabling = 3,
    Streaming = 4,
    /// Only of a microphone: until the client takes no more
    Disabling = 5,
    Releasing = 6,
}

impl State {
    pub fn name(self) -> &'static str {
        match self {
            State::Idle => "IDLE",
            State::CodecConfigured => "CODEC_CONFIGURED",
            State::QosConfigured => "QOS_CONFIGURED",
            State::Enabling => "ENABLING",
            State::Streaming => "STREAMING",
            State::Disabling => "DISABLING",
            State::Releasing => "RELEASING",
        }
    }
}

/// Answers of the control point (5, table 5.1)
mod response {
    pub const SUCCESS: u8 = 0;
    pub const UNSUPPORTED_OPCODE: u8 = 1;
    pub const INVALID_LENGTH: u8 = 2;
    pub const INVALID_ASE: u8 = 3;
    pub const INVALID_TRANSITION: u8 = 4;
    pub const INVALID_DIRECTION: u8 = 5;
}

/// Which way the audio goes, as the headphones see it
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Sink,
    Source,
}

impl Direction {
    pub fn name(self) -> &'static str {
        match self {
            Direction::Sink => "SINK",
            Direction::Source => "SOURCE",
        }
    }
}

/// Coding format, company, and the company's number for the codec
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Codec {
    pub format: u8,
    pub company: u16,
    pub number: u16,
}

pub const LC3: u8 = 6;

/// The parameters of Config QoS
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Qos {
    /// The names of the stream: its group and its number there
    pub group: u8,
    pub stream: u8,
    /// In microseconds
    pub sdu_interval: u32,
    pub framing: u8,
    pub phy: u8,
    pub max_sdu: u16,
    pub retransmissions: u8,
    /// In milliseconds
    pub latency: u16,
    /// In microseconds
    pub presentation_delay: u32,
}

/// What a write wants of one endpoint
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Operation {
    ConfigCodec { latency: u8, phy: u8, codec: Codec, configuration: Vec<u8> },
    ConfigQos(Qos),
    Enable(Vec<u8>),
    ReceiverStartReady,
    Disable,
    ReceiverStopReady,
    UpdateMetadata(Vec<u8>),
    Release,
}

/// Why a write means nothing
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wrong {
    Opcode,
    Length,
}

/// The numbers of the endpoints a write is for, each with what it wants
pub fn operations(write: &[u8]) -> Result<Vec<(u8, Operation)>, Wrong> {
    let mut left = Fields(write);
    let opcode = left.byte().ok_or(Wrong::Length)?;
    if !(1..=8).contains(&opcode) {
        return Err(Wrong::Opcode);
    }
    let count = left.byte().filter(|count| *count > 0).ok_or(Wrong::Length)?;
    let read = |_| Some((left.byte()?, left.operation(opcode)?));
    let operations = (0..count).map(read).collect::<Option<Vec<_>>>().ok_or(Wrong::Length)?;
    if left.0.is_empty() { Ok(operations) } else { Err(Wrong::Length) }
}

/// Reads fields, lowest byte first
struct Fields<'a>(&'a [u8]);

impl Fields<'_> {
    fn number(&mut self, length: usize) -> Option<u32> {
        let (bytes, rest) = self.0.split_at_checked(length)?;
        self.0 = rest;
        Some(bytes.iter().rev().fold(0, |n, b| n << 8 | u32::from(*b)))
    }

    fn byte(&mut self) -> Option<u8> {
        self.number(1).map(|n| n as u8)
    }

    fn short(&mut self) -> Option<u16> {
        self.number(2).map(|n| n as u16)
    }

    /// With the length before them
    fn bytes(&mut self) -> Option<Vec<u8>> {
        let length = self.byte()?;
        let (bytes, rest) = self.0.split_at_checked(length.into())?;
        self.0 = rest;
        Some(bytes.to_vec())
    }

    fn operation(&mut self, opcode: u8) -> Option<Operation> {
        Some(match opcode {
            1 => Operation::ConfigCodec {
                latency: self.byte()?,
                phy: self.byte()?,
                codec: Codec { format: self.byte()?, company: self.short()?, number: self.short()? },
                configuration: self.bytes()?,
            },
            2 => Operation::ConfigQos(Qos {
                group: self.byte()?,
                stream: self.byte()?,
                sdu_interval: self.number(3)?,
                framing: self.byte()?,
                phy: self.byte()?,
                max_sdu: self.short()?,
                retransmissions: self.byte()?,
                latency: self.short()?,
                presentation_delay: self.number(3)?,
            }),
            3 => Operation::Enable(self.bytes()?),
            4 => Operation::ReceiverStartReady,
            5 => Operation::Disable,
            6 => Operation::ReceiverStopReady,
            7 => Operation::UpdateMetadata(self.bytes()?),
            8 => Operation::Release,
            _ => return None,
        })
    }
}

/// What the endpoints say they would like. A source may follow it
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Preferred {
    pub framing: u8,
    pub retransmissions: u8,
    /// In milliseconds
    pub latency: u16,
}

pub const PREFERRED_PHY: u8 = 2;
/// The presentation delays they take, in microseconds
pub const PRESENTATION_DELAYS: [u32; 2] = [10_000, 40_000];

/// What is to be done, in order
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    /// Notify the control point's answer
    Answer(Vec<u8>),
    /// Notify the endpoint at this place: its state may be a new one
    Tell(usize),
    /// A new state that nobody can be told any more
    Changed(usize),
    OpenPath(u16, Direction),
    ClosePath(u16, Direction),
    /// The client is ready for the audio of the microphone at this place
    Send(u16, usize),
    /// [`Endpoints::released`] is due soon
    FinishRelease(usize),
}

pub struct Endpoint {
    pub direction: Direction,
    pub state: State,
    pub codec: Codec,
    pub configuration: Vec<u8>,
    pub qos: Qos,
    metadata: Vec<u8>,
    /// The stream that is up for it, once its data has a way
    path: Option<u16>,
}

pub struct Endpoints {
    endpoints: Vec<Endpoint>,
    preferred: Preferred,
    /// The streams that are up, with their names
    streams: Vec<(u16, u8, u8)>,
}

impl Endpoints {
    /// They have the numbers from 1, first those that play
    pub fn new(sinks: usize, sources: usize, preferred: Preferred) -> Endpoints {
        let directions = std::iter::repeat_n(Direction::Sink, sinks);
        let directions = directions.chain(std::iter::repeat_n(Direction::Source, sources));
        let idle = |direction| Endpoint {
            direction,
            state: State::Idle,
            codec: Codec::default(),
            configuration: Vec::new(),
            qos: Qos::default(),
            metadata: Vec::new(),
            path: None,
        };
        Endpoints { endpoints: directions.map(idle).collect(), preferred, streams: Vec::new() }
    }

    pub fn all(&self) -> &[Endpoint] {
        &self.endpoints
    }

    /// What reading an endpoint gives (4.1, tables 4.3 to 4.5)
    pub fn value(&self, place: usize) -> Vec<u8> {
        let e = &self.endpoints[place];
        let three = |n: u32| [n as u8, (n >> 8) as u8, (n >> 16) as u8];
        let mut value = vec![place as u8 + 1, e.state as u8];
        match e.state {
            State::Idle | State::Releasing => {}
            State::CodecConfigured => {
                let p = &self.preferred;
                value.extend([p.framing, PREFERRED_PHY, p.retransmissions]);
                value.extend(p.latency.to_le_bytes());
                // Of these it prefers none
                value.extend(PRESENTATION_DELAYS.iter().chain(&[0, 0]).flat_map(|delay| three(*delay)));
                value.push(e.codec.format);
                value.extend([e.codec.company, e.codec.number].map(u16::to_le_bytes).as_flattened());
                value.push(e.configuration.len() as u8);
                value.extend(&e.configuration);
            }
            State::QosConfigured => {
                let q = &e.qos;
                value.extend([q.group, q.stream]);
                value.extend(three(q.sdu_interval));
                value.extend([q.framing, q.phy]);
                value.extend(q.max_sdu.to_le_bytes());
                value.push(q.retransmissions);
                value.extend(q.latency.to_le_bytes());
                value.extend(three(q.presentation_delay));
            }
            State::Enabling | State::Streaming | State::Disabling => {
                value.extend([e.qos.group, e.qos.stream, e.metadata.len() as u8]);
                value.extend(&e.metadata);
            }
        }
        value
    }

    /// A write to the control point
    pub fn write(&mut self, write: &[u8]) -> Vec<Act> {
        const EVERY: u8 = 0xFF;
        let opcode = write.first().copied().unwrap_or_default();
        let operations = match operations(write) {
            Ok(operations) => operations,
            Err(wrong) => {
                let code = match wrong {
                    Wrong::Opcode => response::UNSUPPORTED_OPCODE,
                    Wrong::Length => response::INVALID_LENGTH,
                };
                return vec![Act::Answer(vec![opcode, EVERY, 0, code, 0])];
            }
        };
        let mut answer = vec![opcode, operations.len() as u8];
        let mut acts = Vec::new();
        for (number, operation) in operations {
            let place = usize::from(number).wrapping_sub(1);
            let code = if place < self.endpoints.len() {
                self.operate(place, operation, &mut acts)
            } else {
                response::INVALID_ASE
            };
            answer.extend([number, code, 0]);
        }
        acts.insert(0, Act::Answer(answer));
        acts
    }

    /// Returns the answer's code
    fn operate(&mut self, place: usize, operation: Operation, acts: &mut Vec<Act>) -> u8 {
        use Operation::*;
        use State::*;
        let e = &mut self.endpoints[place];
        let of_receiver = matches!(operation, ReceiverStartReady | ReceiverStopReady);
        if of_receiver && e.direction == Direction::Sink {
            // It is the receiver itself (5.4, 5.6)
            return response::INVALID_DIRECTION;
        }
        let allowed: &[State] = match operation {
            ConfigCodec { .. } => &[Idle, CodecConfigured, QosConfigured],
            ConfigQos(_) => &[CodecConfigured, QosConfigured],
            Enable(_) => &[QosConfigured],
            ReceiverStartReady if e.path.is_none() => &[],
            ReceiverStartReady => &[Enabling],
            Disable | UpdateMetadata(_) => &[Enabling, Streaming],
            ReceiverStopReady => &[Disabling],
            Release => &[CodecConfigured, QosConfigured, Enabling, Streaming, Disabling],
        };
        if !allowed.contains(&e.state) {
            return response::INVALID_TRANSITION;
        }
        let mut after = Vec::new();
        match operation {
            ConfigCodec { codec, configuration, .. } => {
                (e.codec, e.configuration, e.state) = (codec, configuration, CodecConfigured);
            }
            ConfigQos(qos) => (e.qos, e.state) = (qos, QosConfigured),
            Enable(metadata) => {
                (e.metadata, e.state) = (metadata, Enabling);
                // Its stream may have come first
                let names = (e.qos.group, e.qos.stream);
                if let Some(&(handle, ..)) = self.streams.iter().find(|s| (s.1, s.2) == names) {
                    after = e.connect(handle, place);
                }
            }
            ReceiverStartReady => {
                e.state = Streaming;
                after.extend(e.path.map(|handle| Act::Send(handle, place)));
            }
            Disable => e.state = if e.direction == Direction::Source { Disabling } else { QosConfigured },
            ReceiverStopReady => e.state = QosConfigured,
            UpdateMetadata(metadata) => e.metadata = metadata,
            Release => {
                e.state = Releasing;
                after.push(Act::FinishRelease(place));
            }
        }
        acts.push(Act::Tell(place));
        acts.extend(after);
        response::SUCCESS
    }

    /// A while after it was released, so that the client sees that first
    pub fn released(&mut self, place: usize) -> Vec<Act> {
        let e = &mut self.endpoints[place];
        if e.state != State::Releasing {
            return Vec::new();
        }
        e.state = State::Idle;
        let path = e.path.take().map(|handle| Act::ClosePath(handle, e.direction));
        path.into_iter().chain([Act::Tell(place)]).collect()
    }

    /// Whether an endpoint is set up for the stream with these names
    pub fn expects(&self, group: u8, stream: u8) -> bool {
        let ready = |e: &Endpoint| matches!(e.state, State::QosConfigured | State::Enabling);
        self.endpoints.iter().any(|e| ready(e) && (e.qos.group, e.qos.stream) == (group, stream))
    }

    pub fn stream_up(&mut self, handle: u16, group: u8, stream: u8) -> Vec<Act> {
        self.streams.push((handle, group, stream));
        let of_stream = |e: &Endpoint| e.state == State::Enabling && (e.qos.group, e.qos.stream) == (group, stream);
        let endpoints = self.endpoints.iter_mut().enumerate().filter(|(_, e)| of_stream(e));
        endpoints.flat_map(|(place, e)| e.connect(handle, place)).collect()
    }

    pub fn stream_down(&mut self, handle: u16) -> Vec<Act> {
        self.streams.retain(|s| s.0 != handle);
        let mut acts = Vec::new();
        for (place, e) in self.endpoints.iter_mut().enumerate() {
            if e.path.take_if(|path| *path == handle).is_some()
                && matches!(e.state, State::Streaming | State::Disabling)
            {
                e.state = State::QosConfigured;
                acts.push(Act::Tell(place));
            }
        }
        acts
    }

    /// The link is gone, and with it all that was set up
    pub fn reset(&mut self) -> Vec<Act> {
        let count = |direction| self.endpoints.iter().filter(|e| e.direction == direction).count();
        *self = Endpoints::new(count(Direction::Sink), count(Direction::Source), self.preferred);
        (0..self.endpoints.len()).map(Act::Changed).collect()
    }

    /// The endpoints of the stream with these names, with their places
    pub fn of_stream(&self, group: u8, stream: u8) -> impl Iterator<Item = (usize, &Endpoint)> {
        let all = self.endpoints.iter().enumerate();
        all.filter(move |(_, e)| e.state != State::Idle && (e.qos.group, e.qos.stream) == (group, stream))
    }
}

impl Endpoint {
    /// Its stream is up while it is being enabled. One that plays is ready at
    /// once: it is itself the receiver. A microphone waits for the client
    fn connect(&mut self, handle: u16, place: usize) -> Vec<Act> {
        let known = self.path.replace(handle) == Some(handle);
        let open = (!known).then_some(Act::OpenPath(handle, self.direction));
        let ready = self.direction == Direction::Sink;
        if ready {
            self.state = State::Streaming;
        }
        open.into_iter().chain(ready.then_some(Act::Tell(place))).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PREFERRED: Preferred = Preferred { framing: 0, retransmissions: 2, latency: 20 };
    /// aptX Lite, as a Qualcomm source sets it up
    const VENDOR: [u8; 21] = [1, 1, 1, 1, 2, 0xFF, 0x0A, 0, 2, 0, 13, 2, 0x81, 8, 5, 0x83, 1, 0, 0, 0, 1];
    const QOS: [u8; 18] = [2, 1, 1, 1, 0, 0x10, 0x27, 0, 0, 2, 0x9B, 0, 2, 0x14, 0, 0x40, 0x9C, 0];
    const HANDLE: u16 = 0x60;

    fn vendor() -> Vec<u8> {
        let mut write = VENDOR[..20].to_vec();
        write.extend([3, 4, 0x6C, 0]);
        write
    }

    fn of(write: &[u8], number: u8) -> Vec<u8> {
        let mut write = write.to_vec();
        write[2] = number;
        write
    }

    fn code(acts: &[Act]) -> u8 {
        match &acts[0] {
            Act::Answer(answer) => answer[3],
            other => panic!("{other:?} before the answer"),
        }
    }

    fn enabled(number: u8) -> Endpoints {
        let mut e = Endpoints::new(1, 1, PREFERRED);
        for write in [vendor(), QOS.to_vec(), vec![3, 1, 1, 4, 3, 2, 4, 0]] {
            assert_eq!(code(&e.write(&of(&write, number))), response::SUCCESS);
        }
        e
    }

    #[test]
    fn a_vendor_codec_is_taken_as_it_is() {
        let mut e = Endpoints::new(1, 0, PREFERRED);
        assert_eq!(e.write(&vendor()), [Act::Answer(vec![1, 1, 1, 0, 0]), Act::Tell(0)]);
        let expected = [
            &[1, 1, 0, 2, 2, 20, 0][..],
            &[0x10, 0x27, 0, 0x40, 0x9C, 0, 0, 0, 0, 0, 0, 0],
            &[0xFF, 0x0A, 0, 2, 0, 13],
            &vendor()[11..],
        ];
        assert_eq!(e.value(0), expected.concat());
        e.write(&QOS);
        assert_eq!(e.value(0), [&[1, 2][..], &QOS[3..]].concat());
    }

    #[test]
    fn a_sink_streams_as_soon_as_its_stream_is_up() {
        let mut e = enabled(1);
        assert!(e.expects(1, 0) && !e.expects(1, 1));
        assert_eq!(e.stream_up(HANDLE, 1, 0), [Act::OpenPath(HANDLE, Direction::Sink), Act::Tell(0)]);
        assert_eq!(e.value(0), [1, 4, 1, 0, 4, 3, 2, 4, 0]);
        // Released: idle only later, then without its path
        let acts = e.write(&[8, 1, 1]);
        assert_eq!(acts[1..], [Act::Tell(0), Act::FinishRelease(0)]);
        assert_eq!(e.value(0), [1, 6]);
        assert_eq!(e.released(0), [Act::ClosePath(HANDLE, Direction::Sink), Act::Tell(0)]);
        assert_eq!((e.value(0), e.released(0)), (vec![1, 0], vec![]));
    }

    #[test]
    fn a_released_endpoint_may_lose_its_stream_first() {
        let mut e = enabled(1);
        e.stream_up(HANDLE, 1, 0);
        e.write(&[8, 1, 1]);
        assert_eq!(e.stream_down(HANDLE), []);
        assert_eq!(e.released(0), [Act::Tell(0)]);
    }

    #[test]
    fn a_microphone_waits_for_the_client() {
        let mut e = enabled(2);
        assert_eq!(code(&e.write(&[4, 1, 2])), response::INVALID_TRANSITION, "no stream yet");
        assert_eq!(e.stream_up(HANDLE, 1, 0), [Act::OpenPath(HANDLE, Direction::Source)]);
        assert_eq!(e.write(&[4, 1, 2])[1..], [Act::Tell(1), Act::Send(HANDLE, 1)]);
        assert_eq!(e.value(1)[1], State::Streaming as u8);
        e.write(&[5, 1, 2]);
        assert_eq!(e.value(1)[1], State::Disabling as u8);
        e.write(&[6, 1, 2]);
        assert_eq!(e.value(1)[1], State::QosConfigured as u8);
    }

    #[test]
    fn a_stream_can_come_before_enable() {
        let mut e = Endpoints::new(1, 0, PREFERRED);
        e.write(&vendor());
        e.write(&QOS);
        assert!(e.expects(1, 0));
        assert_eq!(e.stream_up(HANDLE, 1, 0), []);
        let acts = e.write(&[3, 1, 1, 0]);
        assert_eq!(acts[1..], [Act::Tell(0), Act::OpenPath(HANDLE, Direction::Sink), Act::Tell(0)]);
        // Lost, and set up once more
        assert_eq!(e.stream_down(HANDLE), [Act::Tell(0)]);
        assert_eq!(e.value(0)[1], State::QosConfigured as u8);
        assert_eq!(e.reset(), [Act::Changed(0)]);
        assert_eq!(e.value(0), [1, 0]);
    }

    #[test]
    fn wrong_writes_are_refused() {
        let mut e = Endpoints::new(1, 0, PREFERRED);
        assert_eq!(e.write(&[9, 1, 1]), [Act::Answer(vec![9, 0xFF, 0, response::UNSUPPORTED_OPCODE, 0])]);
        for cut in [&vendor()[..8], &QOS[..9], &[8, 0], &[8, 1, 1, 1], &[1]] {
            assert_eq!(code(&e.write(cut)), response::INVALID_LENGTH, "{cut:?}");
        }
        assert_eq!(code(&e.write(&of(&vendor(), 2))), response::INVALID_ASE);
        assert_eq!(code(&e.write(&of(&vendor(), 0))), response::INVALID_ASE);
        assert_eq!(code(&e.write(&[3, 1, 1, 0])), response::INVALID_TRANSITION);
        assert_eq!(code(&e.write(&[4, 1, 1])), response::INVALID_DIRECTION);
    }
}
