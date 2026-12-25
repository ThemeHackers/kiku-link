use bt_proto::sdp::Element;

use super::*;
use crate::acl::AclTx;
use crate::l2cap::L2cap;
use crate::link::Links;
use crate::sdp::SdpClient;

const A: BdAddr = BdAddr([0, 0xA2, 0xD0, 0, 0, 2]);
const B: BdAddr = BdAddr([0, 0xA2, 0xD0, 0, 0, 3]);
const H: u16 = 0x0B;
const SCO: u16 = 0x0C;
const MS: Duration = Duration::from_millis(1);
const LINK: SyncLink =
    SyncLink { link_type: LinkType::Esco, interval: 12, window: 2, rx_len: 60, tx_len: 60, air_mode: 3 };

/// The module on a link; what RFCOMM and SDP would tell comes from the test
struct Sim {
    h: Hfp,
    core: Core,
    app: App,
    now: Time,
}

impl Sim {
    fn new(voice: bool) -> Sim {
        let mut links = Links::new(20 * 1000 * MS, false);
        let up = bt_proto::hci::Event::ConnectionComplete { status: 0, handle: H, addr: A, link_type: LinkType::Acl };
        links.on_event(Time::ZERO, &up);
        let core = Core { links, l2cap: L2cap::default(), tx: AclTx::default(), sdp: SdpClient::default() };
        let mut s = Sim { h: Hfp::new(true, voice), core, app: App::default(), now: Time::ZERO };
        s.h.on_ready(64, 8, true);
        s.take();
        s
    }

    /// What is told and asked for, with all data sent
    fn take(&mut self) -> (Vec<Command>, Vec<HfpEvent>) {
        self.h.on_all_sent(self.now);
        let (mut commands, mut events) = (Vec::new(), Vec::new());
        while let Some(o) = self.h.next_output() {
            match o {
                Output::Command(c) => commands.push(c),
                Output::Event { event, .. } => events.push(event),
            }
        }
        (commands, events)
    }

    fn events(&mut self) -> Vec<HfpEvent> {
        self.take().1
    }

    fn id(&self) -> u32 {
        self.h.peer.as_ref().unwrap().id
    }

    fn channel(&mut self, event: AppEvent) {
        self.h.on_channel(self.now, &mut self.core, &mut self.app, event);
    }

    fn says(&mut self, text: &str) {
        let id = self.id();
        self.channel(AppEvent::Data { id, data: text.as_bytes().to_vec() });
    }

    fn connect(&mut self) {
        self.h.connect(self.now, &mut self.core, &mut self.app, A);
    }

    fn records(&mut self, result: &Result<Vec<Record>, QueryError>) {
        let id = self.id();
        self.h.on_records(self.now, &mut self.core, &mut self.app, id, result);
    }

    fn opened(&mut self) {
        self.connect();
        let rfcomm = Element::Sequence(vec![Element::Uuid(uuid::RFCOMM), Element::U8(7)]);
        let protocols = Element::Sequence(vec![rfcomm]);
        self.records(&Ok(vec![Record(vec![(attribute::PROTOCOL_DESCRIPTOR_LIST, protocols)])]));
        let id = self.id();
        self.channel(AppEvent::Open { id, mtu: 100 });
        assert_eq!(self.events(), [HfpEvent::Opening]);
    }

    /// Up and quiet, with headphones of these features and codecs
    fn up(voice: bool, features: u32, codecs: &str) -> Sim {
        let mut s = Sim::new(voice);
        s.opened();
        s.says(&format!("AT+BRSF={features}\rAT+BAC={codecs}\rAT+CMER=3,0,0,1\r"));
        assert!(matches!(s.events()[..], [HfpEvent::Up { .. }]));
        s.now += SETTLE;
        s
    }

    fn start(&mut self, max: Option<u8>) -> Result<(), Refusal> {
        self.h.start_audio(self.now, &mut self.core, &mut self.app, max)
    }

    fn timeout(&mut self) {
        self.now = self.h.next_timeout().expect("nothing to wait for");
        self.h.on_timeout(self.now, &mut self.core, &mut self.app);
    }

    fn complete(&mut self, status: u8) {
        self.h.on_all_sent(self.now);
        self.h.on_complete(self.now, status, SCO, A, LINK);
    }

    fn with_audio() -> Sim {
        let mut s = Sim::up(true, 0x80, "1,2");
        s.start(None).unwrap();
        s.says("AT+BCS=2\r");
        s.complete(0);
        s.take();
        s
    }
}

fn setup(params: SyncParams) -> Command {
    Command::SetupSynchronousConnection { handle: H, params }
}

fn disconnect() -> Command {
    Command::Disconnect { handle: SCO, reason: status::REMOTE_USER_TERMINATED }
}

#[test]
fn nothing_is_opened_unasked() {
    let mut s = Sim::new(false);
    s.h = Hfp::new(false, false);
    s.connect();
    assert!(s.h.peer.is_none() && s.h.is_idle());
    // Nor to a device without a link
    s.h = Hfp::new(true, true);
    s.h.connect(s.now, &mut s.core, &mut s.app, B);
    assert!(s.h.peer.is_none());
}

#[test]
fn connections_that_fail() {
    let mut s = Sim::new(true);
    s.connect();
    s.records(&Ok(vec![]));
    let failed = |status, refused| HfpEvent::Failed { status, refused };
    assert_eq!(s.events(), [HfpEvent::Opening, failed(status::UNSUPPORTED_REMOTE_FEATURE, false)]);
    s.connect();
    s.records(&Err(QueryError::NoAnswer));
    assert_eq!(s.events()[1], failed(status::UNSPECIFIED_ERROR, false));
    for (end, refused) in [(End::Declined, true), (End::NoAnswer, false), (End::Remote, false)] {
        s.opened();
        let id = s.id();
        s.channel(AppEvent::Closed { id, end });
        assert!(matches!(s.events()[..], [HfpEvent::Failed { refused: r, .. }] if r == refused));
    }
    // Headphones that say nothing
    s.opened();
    s.timeout();
    assert_eq!((s.now, s.events()), (SETUP_TIMEOUT, vec![failed(status::CONNECTION_TIMEOUT, false)]));
    s.opened();
    s.h.on_link_down(H);
    assert_eq!(s.events(), [failed(status::CONNECTION_TIMEOUT, false)]);
    assert_eq!(s.h.next_timeout(), None);
}

#[test]
fn an_answer_to_an_older_query_is_not_taken() {
    let mut s = Sim::new(true);
    s.connect();
    let old = s.id();
    s.h.close(s.now, &mut s.core, &mut s.app, A);
    s.connect();
    s.h.on_records(s.now, &mut s.core, &mut s.app, old, &Ok(vec![]));
    assert!(s.h.peer.is_some());
}

#[test]
fn the_headphones_open_it_themselves() {
    let mut s = Sim::new(true);
    s.channel(AppEvent::Accepted { id: FIRST_SERVED_ID, handle: H });
    s.channel(AppEvent::Open { id: FIRST_SERVED_ID, mtu: 100 });
    s.says("AT+BRSF=0\rAT+CMER=3,0,0,1\r");
    assert_eq!(s.events(), [HfpEvent::Opening, HfpEvent::Up { codecs: vec![1] }]);
    // One is enough
    s.connect();
    s.channel(AppEvent::Accepted { id: FIRST_SERVED_ID + 1, handle: H });
    assert_eq!((s.id(), s.events()), (FIRST_SERVED_ID, vec![]));
    // While theirs is looked up it is taken instead
    let mut s = Sim::new(true);
    s.connect();
    s.channel(AppEvent::Accepted { id: FIRST_SERVED_ID, handle: H });
    assert_eq!(s.id(), FIRST_SERVED_ID);
    let mut s = Sim::new(true);
    s.channel(AppEvent::Accepted { id: FIRST_SERVED_ID, handle: H + 1 });
    assert!(s.h.peer.is_none());
}

#[test]
fn the_battery_level_without_a_voice_link() {
    let mut s = Sim::up(false, 0x80, "1,2");
    s.says("AT+XAPL=0-0-0,2\rAT+IPHONEACCEV=1,1,6\r");
    assert_eq!(s.events(), [HfpEvent::AppleBattery(6)]);
    assert_eq!(s.start(None), Err(Refusal::NoPath));
    s.h.on_request(s.now, A, LinkType::Sco);
    assert!(matches!(s.take().0[..], [Command::RejectSynchronousConnection { addr: A, .. }]));
}

#[test]
fn audio_waits_until_the_headphones_are_quiet() {
    let mut s = Sim::up(true, 0x80, "1,2");
    s.now -= MS;
    assert_eq!(s.start(None), Err(Refusal::Settling));
    s.now += MS;
    assert_eq!(s.h.check_audio(s.now), Ok(()));
    s.says("AT+CLIP=1\r");
    assert_eq!(s.start(None), Err(Refusal::Settling));
    s.now += QUIET;
    assert_eq!(s.start(None), Ok(()));
    assert_eq!(s.start(None), Err(Refusal::Busy));
    s.h.set_path(ScoPath::None);
    assert_eq!(s.h.check_audio(s.now), Err(Refusal::NoPath));
    assert_eq!(Sim::new(true).start(None), Err(Refusal::NotConnected));
}

#[test]
fn the_best_codec_both_have() {
    for (codecs, max, codec) in [
        ("1,2,3", None, 3),
        ("1,2,3", Some(2), 2),
        ("1,2,3", Some(1), 1),
        ("1,2", None, 2),
        ("1", None, 1),
        ("1,2,9", None, 2),
        ("1,3", Some(2), 1),
    ] {
        let mut s = Sim::up(true, 0x80, codecs);
        s.start(max).unwrap();
        assert_eq!(s.take().0, [], "the codec first");
        s.says(&format!("AT+BCS={codec}\r"));
        let sets = if codec == 1 { &CVSD_SETS[1..] } else { &WIDE_SETS[..] };
        assert_eq!(s.take().0, [setup(sets[0])], "{codecs} {max:?}");
        s.complete(0);
        assert!(matches!(s.events()[..], [HfpEvent::AudioUp { codec: c, packet_len: 60, .. }] if c == codec));
    }
}

#[test]
fn each_parameter_set_is_tried() {
    // Old headphones: no codec to agree on
    let mut s = Sim::up(true, 0, "1");
    s.start(None).unwrap();
    for set in &CVSD_SETS[1..] {
        assert_eq!(s.take(), (vec![setup(*set)], vec![]));
        s.complete(0x0D);
    }
    assert_eq!(s.take(), (vec![], vec![HfpEvent::AudioFailed(0x0D)]));
    // With S4, and refused by the controller
    let mut s = Sim::up(true, 0x280, "1");
    s.start(None).unwrap();
    s.says("AT+BCS=1\r");
    assert_eq!(s.take().0, [setup(CVSD_SETS[0])]);
    s.h.on_refused(s.now, &setup(CVSD_SETS[0]), 0x11);
    assert_eq!(s.take().0, [setup(CVSD_SETS[1])]);
}

#[test]
fn waits_for_audio_end() {
    let mut s = Sim::up(true, 0x80, "1,2");
    let failed = [HfpEvent::AudioFailed(status::CONNECTION_TIMEOUT)];
    s.start(None).unwrap();
    s.timeout();
    assert_eq!(s.events(), failed);
    // A late yes changes nothing
    s.says("AT+BCS=2\r");
    assert_eq!(s.take(), (vec![], vec![]));
    s.now += SETTLE;
    s.start(None).unwrap();
    s.says("AT+BCS=2\r");
    s.take();
    s.timeout();
    assert_eq!(s.events(), failed);
    s.complete(0);
    assert_eq!(s.take(), (vec![disconnect()], vec![]));
}

#[test]
fn other_codecs_while_one_is_offered() {
    let mut s = Sim::up(true, 0x80, "1,2");
    s.start(None).unwrap();
    s.says("AT+BAC=1\r");
    s.says("AT+BCS=1\r");
    assert_eq!(s.take().0, [setup(CVSD_SETS[1])]);
}

#[test]
fn the_audio_connection_is_closed_at_every_step() {
    let released = vec![HfpEvent::AudioReleased];
    let mut s = Sim::up(true, 0x80, "1,2");
    assert!(!s.h.stop_audio(s.now));
    s.start(None).unwrap();
    assert!(s.h.stop_audio(s.now));
    assert_eq!(s.take(), (vec![], released.clone()));
    // While the controller makes it
    for status in [0, 0x0D] {
        s.start(None).unwrap();
        s.says("AT+BCS=2\r");
        s.take();
        s.h.stop_audio(s.now);
        assert_eq!(s.take(), (vec![], vec![]));
        s.complete(status);
        if status == 0 {
            assert_eq!(s.take(), (vec![disconnect()], vec![]));
            s.h.on_disconnected(SCO);
        }
        assert_eq!(s.take(), (vec![], released.clone()));
        s.now += QUIET;
    }
    let mut s = Sim::with_audio();
    s.h.stop_audio(s.now);
    assert_eq!(s.take(), (vec![disconnect()], vec![]));
    s.timeout();
    assert_eq!(s.take(), (vec![], released));
    assert_eq!(s.h.check_audio(s.now), Ok(()));
}

#[test]
fn audio_ends_with_what_is_below() {
    let both = vec![HfpEvent::AudioReleased, HfpEvent::Released];
    let mut s = Sim::with_audio();
    let id = s.id();
    s.channel(AppEvent::Closed { id, end: End::Remote });
    assert_eq!(s.take(), (vec![disconnect()], both.clone()));
    let mut s = Sim::with_audio();
    s.h.on_link_down(H);
    assert_eq!(s.take(), (vec![], both.clone()));
    let mut s = Sim::with_audio();
    s.h.close(s.now, &mut s.core, &mut s.app, B);
    assert_eq!(s.take(), (vec![], vec![]));
    s.h.close(s.now, &mut s.core, &mut s.app, A);
    assert_eq!(s.take(), (vec![disconnect()], both));
}

#[test]
fn headphones_open_it_themselves() {
    let mut s = Sim::up(true, 0x80, "1,2");
    s.says("AT+BCC\r");
    s.says("AT+BCS=2\r");
    assert_eq!(s.take().0, [setup(WIDE_SETS[0])]);
    let mut s = Sim::up(true, 0, "1");
    s.h.on_request(s.now, B, LinkType::Esco);
    assert!(matches!(s.take().0[..], [Command::RejectSynchronousConnection { addr: B, .. }]));
    s.h.on_request(s.now, A, LinkType::Esco);
    assert_eq!(s.take().0, [Command::AcceptSynchronousConnection { addr: A, params: TAKEN_ESCO }]);
    // One at a time
    s.h.on_request(s.now, A, LinkType::Esco);
    assert!(matches!(s.take().0[..], [Command::RejectSynchronousConnection { .. }]));
    s.complete(0);
    assert!(matches!(s.events()[..], [HfpEvent::AudioUp { codec: 1, .. }]));
}

#[test]
fn data_goes_as_the_controller_takes_it() {
    let mut s = Sim::with_audio();
    s.h.on_answered(&Command::WriteSynchronousFlowControlEnable { on: true });
    let mut sent = 0;
    while let Some(room) = s.h.room() {
        let p = s.h.packet(&vec![7; room + 5]).unwrap();
        assert_eq!((&p[..3], p.len()), (&[0x0C, 0, 60][..], 63));
        sent += 1;
    }
    assert_eq!(sent, AHEAD);
    assert_eq!(s.h.packet(&[1]), None);
    s.h.on_completed(H, 1);
    assert_eq!(s.h.room(), None);
    s.h.on_completed(SCO, 1);
    assert_eq!(s.h.room(), Some(60));
    // More than it was given makes no room for more
    s.h.on_completed(SCO, 1000);
    assert_eq!(std::iter::from_fn(|| s.h.packet(&[0])).count(), AHEAD.into());
}

#[test]
fn without_counts_each_received_packet_makes_room_for_one() {
    let mut s = Sim::with_audio();
    assert_eq!(std::iter::from_fn(|| s.h.packet(&[0])).count(), 2);
    assert_eq!(s.h.on_data(&[0x0C, 0x10, 2, 8, 9]), Some((1, &[8, 9][..])));
    assert_eq!(std::iter::from_fn(|| s.h.packet(&[0])).count(), 1);
    // Another link's, and broken ones
    assert_eq!(s.h.on_data(&[0x0D, 0, 1, 8]), None);
    assert_eq!(s.h.on_data(&[0x0C, 0, 9, 8]), None);
    assert_eq!(s.h.on_data(&[0x0C]), None);
    assert_eq!(s.h.room(), None);
}

#[test]
fn a_controller_without_voice_buffers() {
    let mut s = Sim::new(true);
    s.h.on_ready(0, 0, true);
    assert_eq!(s.take().0, []);
    s.opened();
    s.says("AT+BRSF=128\rAT+CMER=3,0,0,1\r");
    s.now += SETTLE;
    assert_eq!(s.start(None), Err(Refusal::NoPath));
}

/// The voice link over USB, on a controller with SCO packets of `sco_len`
fn over_usb(sco_len: u8, codecs: &str) -> Sim {
    let mut s = Sim::new(true);
    s.h.set_path(ScoPath::Isochronous);
    // Its number of packets does not matter there
    s.h.on_ready(sco_len, 0, true);
    assert_eq!(s.take().0, [], "the pace is the transport's");
    s.opened();
    s.says(&format!("AT+BRSF=128\rAT+BAC={codecs}\rAT+CMER=3,0,0,1\r"));
    s.take();
    s.now += SETTLE;
    s
}

#[test]
fn over_usb_a_packet_is_3_ms() {
    for (codecs, codec, setting, len) in
        [("1", 1, VOICE_CVSD, 48), ("1,2", 2, VOICE_TRANSPARENT, 24), ("1,3", 3, VOICE_TRANSPARENT, 24)]
    {
        let mut s = over_usb(255, codecs);
        s.start(None).unwrap();
        s.says(&format!("AT+BCS={codec}\r"));
        s.take();
        s.complete(0);
        assert!(matches!(s.events()[..], [HfpEvent::AudioUp { voice_setting, packet_len, .. }]
            if (voice_setting, packet_len) == (setting, len)));
        // One after the other, whatever was received or completed
        for _ in 0..50 {
            assert_eq!(s.h.room(), Some(len));
            assert_eq!(s.h.packet(&vec![0; len]).unwrap().len(), 3 + len);
        }
        s.h.stop_audio(s.now);
        assert_eq!(s.h.room(), None);
    }
}

#[test]
fn a_controller_whose_packets_are_too_short_for_usb() {
    assert_eq!(over_usb(23, "1,2").start(None), Err(Refusal::NoPath));
    // Enough for a codec's frames, not for samples
    let mut s = over_usb(24, "1");
    s.start(None).unwrap();
    s.says("AT+BCS=1\r");
    s.take();
    s.complete(0);
    assert_eq!(s.take(), (vec![disconnect()], vec![]));
    s.h.on_disconnected(SCO);
    assert_eq!(s.events(), [HfpEvent::AudioFailed(NO_SCO_PATH)]);
}

#[test]
fn audio_that_carries_nothing_is_given_up() {
    let failed = vec![HfpEvent::AudioFailed(NO_SCO_PATH)];
    let mut s = Sim::with_audio();
    s.h.give_up_audio(s.now, NO_SCO_PATH);
    s.h.give_up_audio(s.now, NO_SCO_PATH);
    assert_eq!(s.take(), (vec![disconnect()], vec![]));
    assert_eq!(s.h.room(), None);
    s.h.on_disconnected(SCO);
    assert_eq!(s.take(), (vec![], failed.clone()));
    // Without an answer to that
    let mut s = Sim::with_audio();
    s.h.give_up_audio(s.now, NO_SCO_PATH);
    s.timeout();
    assert_eq!(s.events(), failed);
    // Closed by the application meanwhile
    let mut s = Sim::with_audio();
    s.h.give_up_audio(s.now, NO_SCO_PATH);
    s.h.stop_audio(s.now);
    s.h.on_disconnected(SCO);
    assert_eq!(s.events(), [HfpEvent::AudioReleased]);
    // The link goes down first
    let mut s = Sim::with_audio();
    s.h.give_up_audio(s.now, NO_SCO_PATH);
    s.h.on_link_down(H);
    assert_eq!(s.events(), [failed[0].clone(), HfpEvent::Released]);
    // None is up
    let mut s = Sim::up(true, 0x80, "1,2");
    s.h.give_up_audio(s.now, NO_SCO_PATH);
    assert_eq!(s.take(), (vec![], vec![]));
}

/// A codec no link comes up for
fn without_a_wide_link() -> Sim {
    let mut s = Sim::up(true, 0x80, "1,2");
    s.start(None).unwrap();
    s.says("AT+BCS=2\r");
    for set in WIDE_SETS {
        assert_eq!(s.take().0, [setup(set)]);
        s.complete(0x0D);
    }
    assert_eq!(s.take(), (vec![], vec![]));
    s
}

#[test]
fn cvsd_when_no_link_comes_up_for_a_better_codec() {
    let mut s = without_a_wide_link();
    let at = s.now;
    s.timeout();
    assert_eq!(s.now, at, "at once");
    s.says("AT+BCS=1\r");
    for set in &CVSD_SETS[1..] {
        assert_eq!(s.take(), (vec![setup(*set)], vec![]));
        s.complete(0x0D);
    }
    assert_eq!(s.take(), (vec![], vec![HfpEvent::AudioFailed(0x0D)]));
    let mut s = without_a_wide_link();
    s.h.stop_audio(s.now);
    assert_eq!((s.events(), s.h.next_timeout()), (vec![HfpEvent::AudioReleased], None));
    let mut s = without_a_wide_link();
    s.h.on_link_down(H);
    assert_eq!(s.events(), [HfpEvent::AudioReleased, HfpEvent::Released]);
}

#[test]
fn events_that_do_not_belong_here() {
    let mut s = Sim::with_audio();
    // Complete again, of others, and for nothing asked
    s.h.on_complete(s.now, 0, SCO + 1, B, LINK);
    assert!(matches!(s.take().0[..], [Command::Disconnect { handle, .. }] if handle == SCO + 1));
    s.h.on_complete(s.now, 0x0D, SCO, A, LINK);
    s.h.on_complete(s.now, 0x0D, SCO, B, LINK);
    s.h.on_disconnected(H);
    s.h.on_completed(0xFFFF, 0xFFFF);
    assert_eq!(s.take(), (vec![], vec![]));
    assert!(s.h.room().is_some());
    for n in 0..4 {
        assert_eq!(s.h.on_data(&[0xFF; 3][..n]), None);
    }
}

#[test]
fn the_headphones_get_their_answer_before_the_link() {
    let waiting = || {
        let mut s = Sim::up(true, 0x80, "1,2");
        s.start(None).unwrap();
        s.take();
        s.says("AT+BCS=2\r");
        assert_eq!((s.h.waits_for_data(), s.h.is_idle()), (Some(H), true));
        assert_eq!(s.start(None), Err(Refusal::Busy));
        s
    };
    let mut s = waiting();
    s.h.on_all_sent(s.now);
    assert_eq!((s.h.waits_for_data(), s.take().0), (None, vec![setup(WIDE_SETS[0])]));
    // The controller does not say so
    let mut s = waiting();
    let before = s.now;
    s.timeout();
    assert_eq!((s.now - before, s.h.waits_for_data()), (ANSWER_TIMEOUT, None));
    assert_eq!(s.take().0, [setup(WIDE_SETS[0])]);
    let mut s = waiting();
    s.h.stop_audio(s.now);
    assert_eq!((s.take(), s.h.next_timeout()), ((vec![], vec![HfpEvent::AudioReleased]), None));
}
