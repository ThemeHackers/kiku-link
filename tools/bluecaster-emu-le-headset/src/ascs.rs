//! The Audio Stream Control Service (ASCS 1.0): the streams headphones offer,
//! and the control point that sets them up. No host is needed here: what is
//! to be told or done comes back as a list.

/// The states of a stream endpoint (4.1, table 4.2)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum State {
    Idle = 0,
    CodecConfigured = 1,
    QosConfigured = 2,
    Enabling = 3,
    Streaming = 4,
    /// Only endpoints that send: until the client takes no more
    Disabling = 5,
    Releasing = 6,
}

impl State {
    fn name(self) -> &'static str {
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

/// Operations of the control point (5, table 4.6)
mod opcode {
    pub const CONFIG_CODEC: u8 = 1;
    pub const CONFIG_QOS: u8 = 2;
    pub const ENABLE: u8 = 3;
    pub const RECEIVER_START_READY: u8 = 4;
    pub const DISABLE: u8 = 5;
    pub const RECEIVER_STOP_READY: u8 = 6;
    pub const UPDATE_METADATA: u8 = 7;
    pub const RELEASE: u8 = 8;
}

/// Answers of the control point (5, table 5.1)
mod response {
    pub const SUCCESS: u8 = 0;
    pub const UNSUPPORTED_OPCODE: u8 = 1;
    pub const INVALID_LENGTH: u8 = 2;
    pub const INVALID_ASE: u8 = 3;
    pub const INVALID_TRANSITION: u8 = 4;
    pub const INVALID_DIRECTION: u8 = 5;
    pub const UNSPECIFIED: u8 = 0x0E;
}

/// Unframed, no preferred PHY, 13 retransmissions, 100 ms transport latency
const PREFERRED_QOS: [u8; 5] = [0, 0, 13, 100, 0];
/// Any presentation delay: shortest, longest, and the preferred ones
const PRESENTATION_DELAYS: [u8; 12] = [0; 12];
const CODEC_ID: usize = 5;
/// SDU interval, framing, PHY, SDU size, retransmissions, latency,
/// presentation delay
const QOS: usize = 13;

/// Metadata: the contexts of the audio
const STREAMING_CONTEXTS: u8 = 2;
/// Codec configuration: the sampling frequency, the duration of a frame (and
/// its code for 7.5 ms) and the length of a frame in bytes
const FREQUENCY: u8 = 1;
const FRAME_DURATION: u8 = 2;
const MS_7_5: u8 = 0;
const FRAME_LENGTH: u8 = 4;
pub const CONTEXT_GAME: u16 = 1 << 3;

/// Which Enable operations fail with "unspecified error"
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    All,
    /// Those with the context Game
    Game,
    /// Those of streams with frames of 7.5 ms
    ShortFrames,
}

/// Which way the audio of an endpoint goes, as the headphones see it
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// It plays
    Sink,
    /// It is a microphone
    Source,
}

/// How long a frame is, and at which frequency (as the number in the codec
/// configuration)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frames {
    pub frequency: u8,
    pub length: u16,
}

/// Something the headphones have to do, in order
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    /// Notify the control point's answer
    Answer(Vec<u8>),
    /// Notify the value of the endpoint at this place, and say its state
    Tell { place: usize, value: Vec<u8>, state: &'static str },
    /// Take the audio of a stream, or get ready to send it
    OpenPath(u16, Direction),
    /// The client takes the audio of the microphone from now on. None: its
    /// configuration does not say what to send
    Send(u16, Option<Frames>),
    /// ... and no longer
    StopSending(u16),
}

struct Endpoint {
    direction: Direction,
    state: State,
    codec: [u8; CODEC_ID],
    configuration: Vec<u8>,
    group: u8,
    stream: u8,
    qos: [u8; QOS],
    metadata: Vec<u8>,
    /// The isochronous stream that is up for it
    handle: Option<u16>,
    /// Its audio has a way, until the stream is gone. What is on its way at
    /// Disable and Release still arrives
    open: bool,
    /// Its audio is being sent
    sending: bool,
}

/// The value of a field of length, type and value
fn field(fields: &[u8], wanted: u8) -> Option<&[u8]> {
    let mut left = fields;
    while let [length, rest @ ..] = left {
        let (field, after) = rest.split_at_checked(usize::from(*length))?;
        match field {
            [kind, value @ ..] if *kind == wanted => return Some(value),
            _ => left = after,
        }
    }
    None
}

/// The metadata in the value of an endpoint that has some
pub fn metadata(value: &[u8]) -> Option<&[u8]> {
    match value {
        [_, state, _, _, _, metadata @ ..] if [State::Enabling as u8, State::Streaming as u8].contains(state) => {
            Some(metadata)
        }
        _ => None,
    }
}

pub struct Endpoints {
    endpoints: Vec<Endpoint>,
    refused: Option<Refused>,
    /// A released endpoint stays in Releasing until its stream is gone
    release_waits: bool,
}

/// What an operation wants of one endpoint
struct Operation<'a> {
    id: u8,
    parameters: &'a [u8],
}

/// The operations of a write, one per endpoint. None: its length is wrong.
fn operations(opcode: u8, parameters: &[u8]) -> Option<Vec<Operation<'_>>> {
    let (&count, mut left) = parameters.split_first()?;
    let mut operations = Vec::new();
    for _ in 0..count {
        let (&id, rest) = left.split_first()?;
        let length = match opcode {
            // Target latency and PHY, the codec, and its configuration with
            // its length
            opcode::CONFIG_CODEC => 2 + CODEC_ID + 1 + usize::from(*rest.get(2 + CODEC_ID)?),
            opcode::CONFIG_QOS => 2 + QOS,
            opcode::ENABLE | opcode::UPDATE_METADATA => 1 + usize::from(*rest.first()?),
            _ => 0,
        };
        let (parameters, after) = rest.split_at_checked(length)?;
        operations.push(Operation { id, parameters });
        left = after;
    }
    (left.is_empty() && count > 0).then_some(operations)
}

impl Endpoints {
    /// The endpoints have the numbers from 1, and are in this order
    pub fn new(
        directions: impl IntoIterator<Item = Direction>,
        refused: Option<Refused>,
        release_waits: bool,
    ) -> Endpoints {
        let idle = |direction| Endpoint {
            direction,
            state: State::Idle,
            codec: [0; CODEC_ID],
            configuration: Vec::new(),
            group: 0,
            stream: 0,
            qos: [0; QOS],
            metadata: Vec::new(),
            handle: None,
            open: false,
            sending: false,
        };
        Endpoints { endpoints: directions.into_iter().map(idle).collect(), refused, release_waits }
    }

    /// What reading an endpoint gives (4.1, tables 4.3 to 4.5)
    pub fn value(&self, place: usize) -> Vec<u8> {
        let e = &self.endpoints[place];
        let more = match e.state {
            State::Idle | State::Releasing => Vec::new(),
            State::CodecConfigured => {
                let length = [e.configuration.len() as u8];
                [&PREFERRED_QOS[..], &PRESENTATION_DELAYS, &e.codec, &length, &e.configuration].concat()
            }
            State::QosConfigured => [&[e.group, e.stream][..], &e.qos].concat(),
            State::Enabling | State::Streaming | State::Disabling => {
                [&[e.group, e.stream, e.metadata.len() as u8][..], &e.metadata].concat()
            }
        };
        [&[place as u8 + 1, e.state as u8][..], &more].concat()
    }

    fn tell(&self, place: usize) -> Act {
        Act::Tell { place, value: self.value(place), state: self.endpoints[place].state.name() }
    }

    /// A write to the control point
    pub fn write(&mut self, value: &[u8]) -> Vec<Act> {
        const EVERY: u8 = 0xFF;
        let Some((&opcode, parameters)) = value.split_first() else { return Vec::new() };
        let whole = |code| vec![Act::Answer(vec![opcode, EVERY, 0, code, 0])];
        if !(opcode::CONFIG_CODEC..=opcode::RELEASE).contains(&opcode) {
            return whole(response::UNSUPPORTED_OPCODE);
        }
        let Some(operations) = operations(opcode, parameters) else { return whole(response::INVALID_LENGTH) };
        let mut answer = vec![opcode, operations.len() as u8];
        let (mut changed, mut audio) = (Vec::new(), Vec::new());
        for Operation { id, parameters } in operations {
            let place = usize::from(id).wrapping_sub(1);
            let code = match self.endpoints.get_mut(place) {
                None => response::INVALID_ASE,
                Some(endpoint) => endpoint.operate(opcode, parameters, self.refused, &mut audio),
            };
            answer.extend([id, code, 0]);
            if code == response::SUCCESS {
                changed.push(place);
            }
        }
        let mut acts = vec![Act::Answer(answer)];
        acts.extend(changed.iter().map(|&place| self.tell(place)));
        acts.extend(audio);
        if opcode == opcode::RELEASE {
            for place in changed {
                let endpoint = &mut self.endpoints[place];
                if endpoint.handle.is_none() || !self.release_waits {
                    endpoint.state = State::Idle;
                    (endpoint.handle, endpoint.open) = (None, false);
                    acts.push(self.tell(place));
                }
            }
        }
        acts
    }

    /// Whether an endpoint waits for the stream of this name
    pub fn expects(&self, group: u8, stream: u8) -> bool {
        self.endpoints.iter().any(|e| e.state == State::Enabling && (e.group, e.stream) == (group, stream))
    }

    pub fn stream_up(&mut self, handle: u16, group: u8, stream: u8) -> Vec<Act> {
        let mut acts = Vec::new();
        for place in 0..self.endpoints.len() {
            let e = &mut self.endpoints[place];
            if (e.group, e.stream) == (group, stream) && matches!(e.state, State::Enabling | State::QosConfigured) {
                e.handle = Some(handle);
                if e.state == State::Enabling {
                    let before = e.state;
                    e.has_stream(&mut acts);
                    if e.state != before {
                        acts.push(self.tell(place));
                    }
                }
            }
        }
        acts
    }

    pub fn stream_down(&mut self, handle: u16) -> Vec<Act> {
        let mut acts = Vec::new();
        for place in 0..self.endpoints.len() {
            let e = &mut self.endpoints[place];
            if e.handle.take_if(|h| *h == handle).is_none() {
                continue;
            }
            e.open = false;
            e.stop_sending(handle, &mut acts);
            e.state = match e.state {
                State::Streaming | State::Disabling => State::QosConfigured,
                State::Releasing => State::Idle,
                _ => continue,
            };
            acts.push(self.tell(place));
        }
        acts
    }

    /// The link is gone, and with it all that was set up
    pub fn reset(&mut self) -> Vec<Act> {
        let mut acts = Vec::new();
        for e in &mut self.endpoints {
            if let Some(handle) = e.handle {
                e.stop_sending(handle, &mut acts);
            }
        }
        *self = Endpoints::new(self.endpoints.iter().map(|e| e.direction), self.refused, self.release_waits);
        acts.extend((0..self.endpoints.len()).map(|place| self.tell(place)));
        acts
    }
}

impl Endpoint {
    /// Its stream is up while it is being enabled. One that plays is ready at
    /// once: it is itself the receiver. A microphone waits for the client
    fn has_stream(&mut self, acts: &mut Vec<Act>) {
        let Some(handle) = self.handle else { return };
        if self.direction == Direction::Sink {
            self.state = State::Streaming;
        }
        if !std::mem::replace(&mut self.open, true) {
            acts.push(Act::OpenPath(handle, self.direction));
        }
    }

    fn stop_sending(&mut self, handle: u16, acts: &mut Vec<Act>) {
        if std::mem::take(&mut self.sending) {
            acts.push(Act::StopSending(handle));
        }
    }

    fn frames(&self) -> Option<Frames> {
        let &[frequency] = field(&self.configuration, FREQUENCY)? else { return None };
        let length = field(&self.configuration, FRAME_LENGTH)?.try_into().ok()?;
        Some(Frames { frequency, length: u16::from_le_bytes(length) })
    }

    /// Returns the answer's code
    fn operate(&mut self, opcode: u8, parameters: &[u8], refused: Option<Refused>, audio: &mut Vec<Act>) -> u8 {
        use State::*;
        if matches!(opcode, opcode::RECEIVER_START_READY | opcode::RECEIVER_STOP_READY)
            && self.direction == Direction::Sink
        {
            // The client is no receiver of these (5.4, 5.6)
            return response::INVALID_DIRECTION;
        }
        let allowed: &[State] = match opcode {
            opcode::CONFIG_CODEC => &[Idle, CodecConfigured, QosConfigured],
            opcode::CONFIG_QOS => &[CodecConfigured, QosConfigured],
            opcode::ENABLE => &[QosConfigured],
            opcode::DISABLE | opcode::UPDATE_METADATA => &[Enabling, Streaming],
            opcode::RELEASE => &[CodecConfigured, QosConfigured, Enabling, Streaming, Disabling],
            // Without a stream there is nothing to be ready for
            opcode::RECEIVER_START_READY if self.handle.is_some() => &[Enabling],
            opcode::RECEIVER_START_READY => &[],
            opcode::RECEIVER_STOP_READY => &[Disabling],
            _ => return response::UNSUPPORTED_OPCODE,
        };
        if !allowed.contains(&self.state) {
            return response::INVALID_TRANSITION;
        }
        if let (opcode::DISABLE | opcode::RELEASE, Some(handle)) = (opcode, self.handle) {
            self.stop_sending(handle, audio);
        }
        match opcode {
            opcode::CONFIG_CODEC => {
                self.codec.copy_from_slice(&parameters[2..2 + CODEC_ID]);
                self.configuration = parameters[2 + CODEC_ID + 1..].to_vec();
                self.state = CodecConfigured;
            }
            opcode::CONFIG_QOS => {
                (self.group, self.stream) = (parameters[0], parameters[1]);
                self.qos.copy_from_slice(&parameters[2..]);
                self.state = QosConfigured;
            }
            opcode::ENABLE => {
                if refused.is_some_and(|r| self.refuses(r, &parameters[1..])) {
                    return response::UNSPECIFIED;
                }
                self.metadata = parameters[1..].to_vec();
                self.state = Enabling;
                // The stream may have come first
                self.has_stream(audio);
            }
            opcode::RECEIVER_START_READY => {
                self.state = Streaming;
                self.sending = true;
                audio.extend(self.handle.map(|handle| Act::Send(handle, self.frames())));
            }
            opcode::DISABLE if self.direction == Direction::Source => self.state = Disabling,
            opcode::DISABLE | opcode::RECEIVER_STOP_READY => self.state = QosConfigured,
            opcode::UPDATE_METADATA => self.metadata = parameters[1..].to_vec(),
            _ => self.state = Releasing,
        }
        response::SUCCESS
    }

    fn refuses(&self, refused: Refused, metadata: &[u8]) -> bool {
        match refused {
            Refused::All => true,
            Refused::Game => {
                let contexts = field(metadata, STREAMING_CONTEXTS).and_then(|v| v.try_into().ok());
                contexts.is_some_and(|c| u16::from_le_bytes(c) & CONTEXT_GAME != 0)
            }
            Refused::ShortFrames => field(&self.configuration, FRAME_DURATION) == Some(&[MS_7_5]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LC3: [u8; 5] = [6, 0, 0, 0, 0];
    const HANDLE: u16 = 0x60;

    fn config(id: u8, duration: u8) -> Vec<u8> {
        [&[opcode::CONFIG_CODEC, 1, id, 2, 2][..], &LC3, &[6, 2, 1, 8, 2, 2, duration]].concat()
    }

    fn qos(id: u8) -> Vec<u8> {
        [&[opcode::CONFIG_QOS, 1, id, 1, id][..], &[7; QOS]].concat()
    }

    fn enable(id: u8, contexts: u16) -> Vec<u8> {
        let [low, high] = contexts.to_le_bytes();
        vec![opcode::ENABLE, 1, id, 4, 3, 2, low, high]
    }

    /// The code of the answer to a write for one endpoint
    fn code(endpoints: &mut Endpoints, value: &[u8]) -> u8 {
        match &endpoints.write(value)[0] {
            Act::Answer(answer) => answer[3],
            other => panic!("{other:?} before the answer"),
        }
    }

    fn states(acts: &[Act]) -> Vec<&'static str> {
        acts.iter().filter_map(|a| if let Act::Tell { state, .. } = a { Some(*state) } else { None }).collect()
    }

    fn streaming(refused: Option<Refused>, release_waits: bool) -> Endpoints {
        let mut e = Endpoints::new([Direction::Sink; 2], refused, release_waits);
        for write in [config(1, 1), qos(1), enable(1, 4)] {
            assert_eq!(code(&mut e, &write), response::SUCCESS);
        }
        assert!(e.expects(1, 1) && !e.expects(1, 2));
        let acts = e.stream_up(HANDLE, 1, 1);
        assert_eq!((acts[0].clone(), states(&acts)), (Act::OpenPath(HANDLE, Direction::Sink), vec!["STREAMING"]));
        e
    }

    #[test]
    fn a_microphone_waits_for_its_receiver() {
        let ready = [opcode::RECEIVER_START_READY, 1, 2];
        let stopped = [opcode::RECEIVER_STOP_READY, 1, 2];
        let sends = Act::Send(HANDLE, Some(Frames { frequency: 6, length: 80 }));
        let mut e = Endpoints::new([Direction::Sink, Direction::Source], None, false);
        // 32 kHz, 10 ms, 80 bytes, on the stream of the sink
        let config = [&[opcode::CONFIG_CODEC, 1, 2, 2, 2][..], &LC3, &[10, 2, 1, 6, 2, 2, 1, 3, 4, 80, 0]].concat();
        let qos = [&[opcode::CONFIG_QOS, 1, 2, 1, 1][..], &[7; QOS]].concat();
        for write in [&self::config(1, 1), &self::qos(1), &enable(1, 4), &config, &qos, &enable(2, 2)] {
            assert_eq!(code(&mut e, write), response::SUCCESS);
        }
        assert_eq!(code(&mut e, &ready), response::INVALID_TRANSITION, "no stream yet");
        let acts = e.stream_up(HANDLE, 1, 1);
        assert!(acts.contains(&Act::OpenPath(HANDLE, Direction::Source)));
        assert_eq!((states(&acts), e.value(1)[1]), (vec!["STREAMING"], State::Enabling as u8));
        assert_eq!(code(&mut e, &stopped), response::INVALID_TRANSITION);
        let acts = e.write(&ready);
        assert_eq!((states(&acts), acts.last()), (vec!["STREAMING"], Some(&sends)));
        let acts = e.write(&[opcode::DISABLE, 1, 2]);
        assert_eq!((states(&acts), acts.last()), (vec!["DISABLING"], Some(&Act::StopSending(HANDLE))));
        assert_eq!(e.value(1), [2, 5, 1, 1, 4, 3, 2, 2, 0]);
        assert_eq!(states(&e.write(&stopped)), ["QOS_CONFIGURED"]);
        // It can be enabled again on the same stream, and the link may go
        assert_eq!(states(&e.write(&enable(2, 2))), ["ENABLING"]);
        assert!(e.write(&ready).contains(&sends));
        let mut lost = e.reset();
        assert_eq!((lost.remove(0), states(&lost)), (Act::StopSending(HANDLE), vec!["IDLE", "IDLE"]));
    }

    #[test]
    fn an_endpoint_goes_through_its_states() {
        let mut e = streaming(None, false);
        assert_eq!(e.value(0), [1, 4, 1, 1, 4, 3, 2, 4, 0]);
        assert_eq!((metadata(&e.value(0)), metadata(&e.value(1))), (Some(&[3, 2, 4, 0][..]), None));
        assert_eq!(e.value(1), [2, 0]);
        assert_eq!(states(&e.write(&[opcode::DISABLE, 1, 1])), ["QOS_CONFIGURED"]);
        assert_eq!(e.value(0), [&[1, 2, 1, 1][..], &[7; QOS]].concat());
        assert!(!e.write(&enable(1, 4)).contains(&Act::OpenPath(HANDLE, Direction::Sink)));
        assert_eq!(e.value(0)[1], State::Streaming as u8);
        let acts = e.write(&[opcode::RELEASE, 1, 1]);
        assert_eq!(states(&acts), ["RELEASING", "IDLE"]);
        assert_eq!(e.stream_down(HANDLE), []);
        assert_eq!(code(&mut e, &config(1, 1)), response::SUCCESS);
        let value = e.value(0);
        assert_eq!((value[1], &value[19..24], &value[24..]), (1, &LC3[..], &[6, 2, 1, 8, 2, 2, 1][..]));
    }

    #[test]
    fn a_release_can_wait_for_the_stream() {
        let mut e = streaming(None, true);
        assert_eq!(states(&e.write(&[opcode::RELEASE, 1, 1])), ["RELEASING"]);
        assert_eq!(states(&e.stream_down(HANDLE)), ["IDLE"]);
    }

    #[test]
    fn a_lost_stream_can_be_enabled_again() {
        let mut e = streaming(None, false);
        assert_eq!(states(&e.stream_down(HANDLE)), ["QOS_CONFIGURED"]);
        assert_eq!(code(&mut e, &enable(1, 4)), response::SUCCESS);
        assert_eq!(states(&e.reset()), ["IDLE", "IDLE"]);
    }

    #[test]
    fn wrong_writes_are_refused() {
        let mut e = Endpoints::new([Direction::Sink], None, false);
        assert_eq!(e.write(&[9, 1, 1]), [Act::Answer(vec![9, 0xFF, 0, response::UNSUPPORTED_OPCODE, 0])]);
        for cut in [&config(1, 1)[..8], &qos(1)[..9], &[opcode::RELEASE, 0], &[opcode::RELEASE, 1, 1, 1]] {
            assert_eq!(code(&mut e, cut), response::INVALID_LENGTH, "{cut:?}");
        }
        assert_eq!(code(&mut e, &config(2, 1)), response::INVALID_ASE);
        assert_eq!(code(&mut e, &enable(1, 4)), response::INVALID_TRANSITION);
        assert_eq!(code(&mut e, &[opcode::RECEIVER_START_READY, 1, 1]), response::INVALID_DIRECTION);
    }

    #[test]
    fn some_enables_are_refused() {
        for (refused, duration, contexts, expected) in [
            (Refused::All, 1, 4, response::UNSPECIFIED),
            (Refused::Game, 1, 8, response::UNSPECIFIED),
            (Refused::Game, 1, 4, response::SUCCESS),
            (Refused::ShortFrames, 0, 4, response::UNSPECIFIED),
            (Refused::ShortFrames, 1, 4, response::SUCCESS),
        ] {
            let mut e = Endpoints::new([Direction::Sink], Some(refused), false);
            e.write(&config(1, duration));
            e.write(&qos(1));
            assert_eq!(code(&mut e, &enable(1, contexts)), expected, "{refused:?}");
        }
    }
}
