use bt_proto::l2cap::{CID_SIGNALING, Parsed as Signals, Signal, frame, parse_frame, parse_signals};
use bt_proto::rfcomm::Message as M;

use super::*;
use crate::l2cap::Output;

const T0: Time = Time::ZERO;
const H: u16 = 1;
/// The device's L2CAP channel
const R: u16 = 0x70;

/// RFCOMM on a real L2CAP, and what the device has received
struct Sim {
    l2cap: L2cap,
    r: Rfcomm,
    now: Time,
    cid: u16,
    initiator: bool,
    credits: bool,
    frames: VecDeque<Frame>,
}

impl Sim {
    fn new() -> Sim {
        let mut l2cap = L2cap::default();
        l2cap.serve(psm::RFCOMM, Client::Rfcomm, CHANNEL);
        l2cap.on_link_up(H);
        l2cap.on_security(T0, H, true);
        let (r, frames) = (Rfcomm::default(), VecDeque::new());
        Sim { l2cap, r, now: T0, cid: 0, initiator: true, credits: false, frames }
    }

    /// The device's L2CAP answers everything at once
    fn run(&mut self) {
        while let Some(o) = self.l2cap.next_output() {
            match o {
                Output::Event(_, e) => self.r.on_channel(self.now, &mut self.l2cap, e),
                Output::Secure { .. } | Output::Note(..) | Output::FixedChannels { .. } => panic!("secured already"),
                Output::Frame { frame, .. } => {
                    let (cid, payload) = parse_frame(&frame).unwrap();
                    if cid == R {
                        self.frames.push_back(Frame::parse(payload, self.credits).unwrap());
                    } else {
                        for s in parse_signals(payload) {
                            let Signals::Signal { id, signal } = s else { panic!() };
                            self.on_signal(id, signal);
                        }
                    }
                }
            }
        }
    }

    fn signal(&mut self, id: u8, s: &Signal) {
        self.l2cap.on_frame(self.now, H, &frame(CID_SIGNALING, &s.encode(id)));
    }

    fn on_signal(&mut self, id: u8, s: Signal) {
        match s {
            Signal::ConnectionRequest { scid, .. } => {
                self.cid = scid;
                self.signal(id, &Signal::ConnectionResponse { dcid: R, scid, result: 0, status: 0 });
            }
            Signal::ConnectionResponse { dcid, .. } => self.cid = dcid,
            Signal::ConfigureRequest { .. } => {
                let scid = self.cid;
                self.signal(id, &Signal::ConfigureResponse { scid, flags: 0, result: 0, options: vec![] });
                self.signal(9, &Signal::ConfigureRequest { dcid: scid, flags: 0, options: vec![1, 2, 0xF4, 1] });
            }
            Signal::DisconnectionRequest { dcid, scid } => {
                self.signal(id, &Signal::DisconnectionResponse { dcid, scid });
            }
            _ => {}
        }
    }

    fn input(&mut self, f: &Frame) {
        self.l2cap.on_frame(self.now, H, &frame(self.cid, &f.encode()));
        self.run();
    }

    fn device(&mut self, kind: Kind, dlci: u8) {
        self.input(&Frame::new(!self.initiator, kind, dlci));
    }

    fn data(&mut self, dlci: u8, credits: Option<u8>, data: &[u8]) {
        let f = Frame { credits, data: data.to_vec(), ..Frame::new(!self.initiator, Kind::Uih, dlci) };
        self.input(&f);
    }

    fn message(&mut self, command: bool, m: &M) {
        self.data(0, None, &m.encode(command));
    }

    fn kind(&mut self) -> Option<(Kind, u8)> {
        self.frames.pop_front().map(|f| (f.kind, f.dlci))
    }

    fn told(&mut self) -> (bool, M) {
        let f = self.frames.pop_front().expect("no message");
        assert_eq!((f.kind, f.dlci), (Kind::Uih, 0));
        let Ok(Parsed::Message { command, message }) = M::parse(&f.data) else { panic!() };
        (command, message)
    }

    fn open(&mut self, id: u32, channel: u8) {
        self.r.open(self.now, &mut self.l2cap, id, H, channel);
        self.run();
    }

    fn send(&mut self, id: u32, data: &[u8]) -> bool {
        let sent = self.r.send(&mut self.l2cap, id, data);
        self.run();
        sent
    }

    fn close(&mut self, id: u32) -> bool {
        let closed = self.r.close(self.now, &mut self.l2cap, id);
        self.run();
        closed
    }

    fn wait(&mut self) {
        self.now = self.r.next_timeout().expect("nothing to wait for");
        self.r.on_timeout(self.now, &mut self.l2cap);
        self.run();
    }

    fn events(&mut self) -> Vec<AppEvent> {
        std::iter::from_fn(|| self.r.next_event()).collect()
    }

    /// Answers what opens DLC `dlci`, up to the signals
    fn agree(&mut self, dlci: u8, credits: bool) {
        let (true, M::Parameters(p)) = self.told() else { panic!() };
        assert_eq!((p.dlci, p.flow, p.credits), (dlci, FLOW_ASKED, 7));
        // 500 bytes of L2CAP
        assert_eq!(p.max_frame, 494);
        self.credits = credits;
        let flow = if credits { FLOW_AGREED } else { 0 };
        self.message(false, &M::Parameters(Parameters { flow, max_frame: 100, credits: 2, ..p }));
        assert_eq!(self.kind(), Some((Kind::Sabm, dlci)));
        self.device(Kind::Ua, dlci);
        assert_eq!(self.told(), (true, M::ModemStatus { dlci, signals: SIGNALS_READY }));
    }

    fn signals(&mut self, dlci: u8, signals: u8) {
        self.message(false, &M::ModemStatus { dlci, signals: SIGNALS_READY });
        self.message(true, &M::ModemStatus { dlci, signals });
        assert_eq!(self.told(), (false, M::ModemStatus { dlci, signals }));
    }

    /// DLC 7 to server channel 5 is open
    fn opened(credits: bool) -> Sim {
        let mut s = Sim::new();
        s.open(7, 5);
        assert_eq!(s.kind(), Some((Kind::Sabm, 0)));
        s.device(Kind::Ua, 0);
        s.agree(10, credits);
        s.signals(10, SIGNALS_READY);
        assert_eq!(s.events(), [AppEvent::Open { id: 7, mtu: 100 }]);
        if credits {
            assert_eq!(s.frames.pop_front().unwrap().credits, Some(25));
        }
        assert!(s.frames.is_empty());
        s
    }
}

fn closed(id: u32, end: End) -> Vec<AppEvent> {
    vec![AppEvent::Closed { id, end }]
}

#[test]
fn data_goes_as_far_as_the_credits() {
    let mut s = Sim::opened(true);
    assert!(s.send(7, &[1; 250]));
    // Two frames of three
    assert_eq!((s.frames.len(), s.r.queued(7)), (2, Some(50)));
    s.data(10, Some(1), &[]);
    assert_eq!((s.frames.len(), s.frames[2].data.len(), s.r.queued(7)), (3, 50, Some(0)));
    s.frames.clear();
    // Half of the device's credits are used: it gets new ones
    for n in 0..16 {
        assert!(s.frames.is_empty());
        s.data(10, None, &[n]);
    }
    assert_eq!(s.frames.pop_front().unwrap().credits, Some(16));
    assert_eq!(s.events().len(), 16);
    assert!(!s.send(8, &[1]));
}

#[test]
fn without_credits_the_signals_hold_the_data() {
    let mut s = Sim::opened(false);
    assert!(s.send(7, &[1; 1000]));
    assert_eq!(s.frames.len(), 10);
    s.frames.clear();
    s.message(true, &M::ModemStatus { dlci: 10, signals: SIGNALS_READY | SIGNAL_FLOW_OFF });
    s.told();
    s.send(7, &[1]);
    assert!(s.frames.is_empty());
    s.message(true, &M::FlowOff);
    assert_eq!(s.told(), (false, M::FlowOff));
    s.message(true, &M::ModemStatus { dlci: 10, signals: SIGNALS_READY });
    s.told();
    assert!(s.frames.is_empty());
    s.message(true, &M::FlowOn);
    assert_eq!(s.told(), (false, M::FlowOn));
    assert_eq!(s.kind(), Some((Kind::Uih, 10)));
}

#[test]
fn a_close_waits_for_the_data() {
    let mut s = Sim::opened(true);
    s.send(7, &[1; 250]);
    assert!(s.close(7) && !s.close(7) && !s.send(7, &[1]));
    assert_eq!(s.frames.len(), 2);
    s.frames.clear();
    s.data(10, Some(1), &[1]);
    assert_eq!((s.kind(), s.kind()), (Some((Kind::Uih, 10)), Some((Kind::Disc, 10))));
    // Another client's to the same service waits until it is closed
    s.open(8, 5);
    assert!(s.frames.is_empty());
    s.device(Kind::Ua, 10);
    s.agree(10, true);
    s.signals(10, SIGNALS_READY);
    assert_eq!(s.events(), [AppEvent::Open { id: 8, mtu: 100 }]);
    s.frames.clear();
    // The device closes that one; without a DLC the session ends
    s.device(Kind::Disc, 10);
    assert_eq!((s.kind(), s.events()), (Some((Kind::Ua, 10)), closed(8, End::Remote)));
    s.wait();
    assert_eq!((s.kind(), s.r.sessions.len(), s.r.next_timeout()), (Some((Kind::Disc, 0)), 0, None));
}

#[test]
fn services_that_are_refused() {
    let mut s = Sim::opened(true);
    s.open(8, 5);
    assert_eq!(s.events(), closed(8, End::AlreadyOpen));
    s.open(9, 31);
    assert_eq!(s.events(), closed(9, End::Declined));
    // To the parameters already
    s.open(10, 6);
    s.told();
    s.device(Kind::Dm, 12);
    assert_eq!(s.events(), closed(10, End::Declined));
    // The other one goes on
    assert!(s.send(7, &[1]));
}

#[test]
fn a_device_that_answers_no_more() {
    let mut s = Sim::new();
    s.open(1, 5);
    s.wait();
    assert_eq!((s.now, s.events(), s.r.sessions.len()), (STEP_TIMEOUT, closed(1, End::NoAnswer), 0));

    let mut s = Sim::opened(true);
    s.open(2, 6);
    s.told();
    s.wait();
    assert_eq!(s.events(), closed(2, End::NoAnswer));

    // Without its signals the DLC opens all the same
    let mut s = Sim::new();
    s.open(3, 5);
    s.device(Kind::Ua, 0);
    s.frames.clear();
    s.credits = true;
    s.message(false, &M::Parameters(Parameters { dlci: 10, flow: FLOW_AGREED, priority: 0, max_frame: 0, credits: 0 }));
    s.device(Kind::Ua, 10);
    s.wait();
    assert_eq!((s.now, s.events()), (SIGNALS_TIMEOUT, vec![AppEvent::Open { id: 3, mtu: 1 }]));
    // ... and data that is never taken does not keep it from closing
    s.send(3, &[1]);
    s.close(3);
    s.frames.clear();
    s.wait();
    assert_eq!(s.frames.pop_front().map(|f| f.kind), Some(Kind::Disc));
}

#[test]
fn the_device_opens_the_session() {
    let mut s = Sim::new();
    s.initiator = false;
    s.signal(1, &Signal::ConnectionRequest { psm: psm::RFCOMM, scid: R });
    s.run();
    s.device(Kind::Sabm, 0);
    assert_eq!(s.kind(), Some((Kind::Ua, 0)));
    // Its DLCs find no service here
    s.message(true, &M::Parameters(Parameters { dlci: 4, flow: 15, priority: 0, max_frame: 9, credits: 1 }));
    s.device(Kind::Sabm, 4);
    assert_eq!((s.kind(), s.kind()), (Some((Kind::Dm, 4)), Some((Kind::Dm, 4))));
    // Ours have the other direction bit
    s.open(1, 5);
    s.agree(11, true);
    s.data(11, None, &[1]);
    assert_eq!(s.events(), [AppEvent::Open { id: 1, mtu: 100 }, AppEvent::Data { id: 1, data: vec![1] }]);
    s.frames.clear();
    s.message(true, &M::Test(vec![1, 2]));
    assert_eq!(s.told(), (false, M::Test(vec![1, 2])));
    s.data(0, None, &[0x43, 1]);
    assert_eq!(s.told(), (false, M::NotSupported(0x43)));
}

#[test]
fn the_device_opens_this_sides_service() {
    let ask = |dlci| M::Parameters(Parameters { dlci, flow: FLOW_ASKED, priority: 0, max_frame: 200, credits: 3 });
    // In a session of either side: the direction bit is the initiator's
    for initiator in [false, true] {
        let mut s = if initiator { Sim::opened(true) } else { Sim::new() };
        s.r.serve(1, 100);
        if !initiator {
            s.initiator = false;
            s.signal(1, &Signal::ConnectionRequest { psm: psm::RFCOMM, scid: R });
            s.run();
            s.device(Kind::Sabm, 0);
            s.kind();
        }
        let dlci = 2 | u8::from(initiator);
        s.message(true, &ask(dlci));
        let (false, M::Parameters(p)) = s.told() else { panic!() };
        assert_eq!((p.dlci, p.flow, p.max_frame, p.credits), (dlci, FLOW_AGREED, 200, 7));
        s.credits = true;
        assert_eq!(s.events(), []);
        s.device(Kind::Sabm, dlci);
        assert_eq!(s.kind(), Some((Kind::Ua, dlci)));
        assert_eq!(s.told(), (true, M::ModemStatus { dlci, signals: SIGNALS_READY }));
        s.signals(dlci, SIGNALS_READY);
        assert_eq!(s.events(), [AppEvent::Accepted { id: 100, handle: H }, AppEvent::Open { id: 100, mtu: 200 }]);
        assert!(s.send(100, &[1]));
        s.frames.clear();
        // Another service, and the same one twice
        s.message(true, &ask(dlci + 2));
        s.device(Kind::Sabm, dlci);
        assert_eq!((s.kind(), s.kind()), (Some((Kind::Dm, dlci + 2)), Some((Kind::Dm, dlci))));
        s.device(Kind::Disc, dlci);
        assert_eq!((s.kind(), s.events()), (Some((Kind::Ua, dlci)), closed(100, End::Remote)));
        // At once, without parameters, and refused by its owner
        s.device(Kind::Sabm, dlci);
        assert_eq!(s.kind(), Some((Kind::Ua, dlci)));
        assert_eq!(s.events(), [AppEvent::Accepted { id: 101, handle: H }]);
        s.told();
        assert!(s.close(101));
        assert_eq!(s.kind(), Some((Kind::Disc, dlci)));
    }
}

#[test]
fn a_device_that_does_not_open_what_it_asked_for() {
    let mut s = Sim::opened(true);
    s.r.serve(1, 100);
    s.message(true, &M::Parameters(Parameters { dlci: 3, flow: 15, priority: 0, max_frame: 200, credits: 3 }));
    s.wait();
    assert_eq!(s.r.sessions[0].dlcs.len(), 1);
}

#[test]
fn the_end_of_the_channel_ends_all() {
    for (reason, end) in [
        (CloseReason::LinkDown, End::Remote),
        (CloseReason::Local, End::Disconnected),
        (CloseReason::Remote, End::Remote),
    ] {
        let mut s = Sim::opened(true);
        s.r.on_channel(T0, &mut s.l2cap, ChannelEvent::Closed { cid: s.cid, handle: H, reason });
        assert_eq!(s.events(), closed(7, end));
        assert_eq!(s.r.next_timeout(), None);
    }
    let mut s = Sim::opened(true);
    s.device(Kind::Disc, 0);
    assert_eq!((s.kind(), s.events()), (Some((Kind::Ua, 0)), closed(7, End::Remote)));
    // Opened while the session closes: goes into the next one
    s.open(8, 5);
    assert!(s.frames.is_empty());
    s.wait();
    assert_eq!(s.kind(), Some((Kind::Sabm, 0)));
}

#[test]
fn nonsense_does_no_harm() {
    let mut s = Sim::opened(true);
    let mut x = 1_u32;
    for n in 0..20_000 {
        // xorshift
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        let [a, b, c, d] = x.to_le_bytes();
        let kind = [Kind::Sabm, Kind::Ua, Kind::Dm, Kind::Disc, Kind::Uih][usize::from(a % 5)];
        let dlci = [0, 10, 11, b & 0x3F][usize::from(a >> 6)];
        let data = vec![c, d, b, a, c, d, a, b, c, d];
        let f = Frame { credits: Some(d), data, ..Frame::new(a & 8 != 0, kind, dlci) };
        s.input(&f);
        if n % 50 == 0 {
            s.open(n, 5);
        }
        if n % 77 == 0 && s.r.next_timeout().is_some() {
            s.wait();
        }
        s.frames.clear();
        s.events();
    }
}
