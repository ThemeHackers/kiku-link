//! The headset microphone: whole calls over a transport that takes SCO
//! packets like USB, and over hci-transport's own USB transport

use std::sync::mpsc::Receiver;

use bt_api::voice::{NO_SCO_PATH, VoiceRx, VoiceTx};
use bt_api::{A2dpSource, Adapter, HostError, Voice, VoiceEvent};
use bt_hci::UsbNeeds;

use super::fake::World;
use super::headset::{AHEAD, SCO};
use super::shared_radio::SharedUsb;
use super::usb::UsbFake;
use super::*;

struct Silence;

impl VoiceTx for Silence {
    fn fill(&mut self, out: &mut [u8]) {
        out.fill(0);
    }
}

impl VoiceRx for Silence {
    fn packet(&mut self, _: &[u8], _: u8) {}
}

fn start_voice(voice: bool, sco: bool) -> (Fake, StackHost) {
    let fake = Fake::new(Behaviour { sco, ..paired() });
    let host = try_start(&fake, HostConfig { voice, ..config() }).unwrap();
    (fake, host)
}

#[test]
fn every_call_says_why_there_is_no_voice_link() {
    for (voice, sco, why) in [
        (false, true, HostError::NotEnabled),
        (true, false, HostError::Refused(NO_SCO_PATH)),
        (true, true, HostError::NotConnected),
    ] {
        let (_fake, host) = start_voice(voice, sco);
        host.voice_codec(Some(2));
        assert_eq!((host.voice_enabled(), host.voice_check()), (voice, Err(why)));
        assert_eq!(host.voice_start(Box::new(Silence), Box::new(Silence), false), Err(why));
        let none_open = if voice { HostError::NotConnected } else { why };
        assert_eq!(host.voice_attach(Box::new(Silence), Box::new(Silence)), Err(none_open));
        assert_eq!(host.voice_stop(), if voice { Ok(()) } else { Err(why) });
    }
}

/// Data received, with its status
type Heard = Arc<Mutex<Vec<(Vec<u8>, u8)>>>;

/// Numbers the packets it fills, and keeps those received
#[derive(Clone, Default)]
struct Call {
    filled: u8,
    heard: Heard,
}

impl VoiceTx for Call {
    fn fill(&mut self, out: &mut [u8]) {
        self.filled = self.filled.wrapping_add(1);
        out.fill(self.filled);
    }
}

impl VoiceRx for Call {
    fn packet(&mut self, data: &[u8], status: u8) {
        self.heard.lock().unwrap().push((data.to_vec(), status));
    }
}

/// Headphones with a microphone on a transport like USB
fn headset(codecs: &'static str) -> Behaviour {
    Behaviour { sco: true, is_async: true, is_h2: true, codecs: Some(codecs), ..paired() }
}

fn with_voice() -> HostConfig {
    HostConfig { voice: true, usb: UsbNeeds { sco: true, ..UsbNeeds::default() }, ..config() }
}

struct Session {
    host: Arc<StackHost>,
    events: Receiver<HostEvent>,
    call: Call,
}

impl Session {
    fn new(transport: Box<dyn TransportSource>) -> Session {
        let host = Arc::new(StackHost::start(with_voice(), transport, Arc::default()).unwrap());
        let events = host.take_events().unwrap();
        play(&*host);
        Session { host, events, call: Call::default() }
    }

    /// The headphones need a moment before
    fn asks(&self) {
        until("ready for a voice link", || self.host.voice_check().is_ok());
        assert_eq!(self.host.voice_start(Box::new(self.call.clone()), Box::new(self.call.clone()), false), Ok(()));
    }

    fn next(&self) -> VoiceEvent {
        loop {
            if let HostEvent::Voice(e) = self.events.recv_timeout(Duration::from_secs(10)).expect("no voice event") {
                return e;
            }
        }
    }

    fn comes_up(&self, with: u8) {
        self.asks();
        assert!(matches!(self.next(), VoiceEvent::Established { codec, sco_handle: 0x0C, .. } if codec == with));
    }

    fn fails(&self) {
        self.asks();
        assert!(matches!(self.next(), VoiceEvent::Failed { status: NO_SCO_PATH }));
    }
}

fn received(len: u8, value: u8) -> Vec<u8> {
    [&[SCO, 0, len][..], &vec![value; len.into()]].concat()
}

/// The packets went out whole and in order
fn in_order(w: &World, len: usize) -> bool {
    w.headset.heard.iter().zip(1u8..=255).all(|(p, n)| *p == vec![n; len])
}

#[test]
fn a_call_keeps_to_the_transports_pace() {
    for (codecs, codec, setting, len) in [("1", 1, 0x0060, 48), ("1,2", 2, 0x0043, 24), ("1,2,3", 3, 0x0043, 24)] {
        let fake = Fake::new(headset(codecs));
        let s = Session::new(Box::new(fake.clone()));
        s.comes_up(codec);
        // As many as it takes ahead, and no more until it says so
        until("the packets ahead", || fake.world().headset.heard.len() == AHEAD);
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(fake.world().headset.heard.len(), AHEAD);
        // Beside music and commands, neither waits for the other
        let mut media = s.host.take_media_sink().unwrap();
        for n in 1..=100 {
            assert!(media.send(&packet(true)));
            fake.world().frame(&received(len, n as u8));
            until("a voice packet and a media packet", || {
                let w = fake.world();
                w.headset.heard.len() == AHEAD + n && w.media == n
            });
        }
        assert!(s.host.controller_responds(Duration::from_secs(2)));
        until("what was received", || s.call.heard.lock().unwrap().len() == 100);
        assert_eq!(s.call.heard.lock().unwrap()[41], (vec![42; len.into()], 0));
        s.host.return_media_sink(media);
        assert_eq!(s.host.voice_stop(), Ok(()));
        assert!(matches!(s.next(), VoiceEvent::Released));
        s.host.shutdown();
        let w = fake.world();
        assert!(in_order(&w, len.into()));
        assert_eq!(w.headset.pipes, [Some(setting), None]);
        assert_eq!((w.overruns, w.headset.overruns, w.headset.too_early), (0, 0, 0));
    }
}

/// A PC with too much to do: what is received does not pile up
#[test]
fn a_call_keeps_up_with_slow_turns() {
    let fake = Fake::new(Behaviour { slow_turn: Duration::from_millis(5), ..headset("1,2") });
    let s = Session::new(Box::new(fake.clone()));
    s.comes_up(2);
    for n in 0..200 {
        fake.world().frame(&received(24, n));
        std::thread::sleep(Duration::from_millis(1));
    }
    let fed = std::time::Instant::now();
    until("what was received", || s.call.heard.lock().unwrap().len() == 200);
    assert!(fed.elapsed() < Duration::from_secs(1), "{:?} behind", fed.elapsed());
}

/// Room for the next voice packet as soon as one is handed over: the rest
/// has its turn too
#[test]
fn a_call_that_is_too_much_for_the_pc_stops_nothing_else() {
    let fake = Fake::new(Behaviour { slow_voice: Duration::from_millis(5), ..headset("1,2") });
    let s = Session::new(Box::new(fake.clone()));
    s.comes_up(2);
    for n in 0..200 {
        fake.world().frame(&received(24, n));
        std::thread::sleep(Duration::from_millis(3));
    }
    let heard = s.call.heard.lock().unwrap().len();
    assert!(heard > 100, "{heard}");
    assert!(s.host.controller_responds(Duration::from_secs(1)));
}

/// The transport has the only slot for other packets taken for good: voice
/// goes on
#[test]
fn a_voice_packet_waits_for_no_other() {
    let fake = Fake::new(headset("1,2"));
    let s = Session::new(Box::new(fake.clone()));
    s.comes_up(2);
    until("the packets ahead", || fake.world().headset.heard.len() == AHEAD);
    fake.world().how.sent_is_lost = true;
    let mut media = s.host.take_media_sink().unwrap();
    // This one takes the slot, or what goes to the headphones just then
    assert!(media.send(&packet(true)));
    until("the slot taken", || fake.world().lost == 1);
    let before = fake.world().media;
    for n in 1..=50 {
        fake.world().frame(&received(24, 0));
        until("a voice packet", || fake.world().headset.heard.len() == AHEAD + n);
    }
    assert!(media.send(&packet(true)));
    std::thread::sleep(Duration::from_millis(30));
    let w = fake.world();
    assert_eq!((w.media, w.overruns, w.headset.overruns), (before, 0, 0));
}

#[test]
fn a_controller_without_a_link_for_the_better_codec() {
    let fake = Fake::new(Behaviour { esco: [0x0D, 0x0D, 0x0D].into(), ..headset("1,2") });
    let s = Session::new(Box::new(fake.clone()));
    s.comes_up(1);
    let settings: Vec<u16> = fake.world().headset.setups.iter().map(|s| s.0).collect();
    assert_eq!(settings, [0x43, 0x43, 0x60, 0x60]);
    until("packets", || fake.world().headset.heard.len() == AHEAD);
    assert!(in_order(&fake.world(), 48));
}

#[test]
fn a_call_without_pipes_is_closed() {
    let fake = Fake::new(Behaviour { no_pipes: true, ..headset("1,2") });
    let s = Session::new(Box::new(fake.clone()));
    s.fails();
    {
        let w = fake.world();
        assert_eq!((w.headset.audio, w.headset.heard.len()), (false, 0));
        assert_eq!(w.headset.pipes, [Some(0x43), None]);
    }
    // They stop during the next one
    fake.world().how.no_pipes = false;
    s.comes_up(2);
    fake.world().how.no_pipes = true;
    assert!(matches!(s.next(), VoiceEvent::Failed { status: NO_SCO_PATH }));
    assert!(!fake.world().headset.audio && s.host.is_connected());
}

#[test]
fn a_call_ends_with_whatever_carries_it() {
    let ends: [fn(&mut World); 3] = [
        |w| w.ends_audio(0x13),
        |w| w.link_down(status::CONNECTION_TIMEOUT),
        // The voice link is told of first
        |w| {
            w.ends_audio(0x08);
            w.link_down(status::CONNECTION_TIMEOUT);
        },
    ];
    for end in ends {
        let fake = Fake::new(headset("1,2"));
        let s = Session::new(Box::new(fake.clone()));
        s.comes_up(2);
        end(&mut fake.world());
        assert!(matches!(s.next(), VoiceEvent::Released));
        until("the pipes stopped", || fake.world().headset.pipes == [Some(0x43), None]);
    }
    let fake = Fake::new(headset("1,2"));
    let s = Session::new(Box::new(fake.clone()));
    s.comes_up(2);
    fake.world().unplug();
    until("the end", || !fake.world().open);
    assert_eq!(fake.world().headset.pipes, [Some(0x43), None]);
    assert!(s.host.voice_stop().is_err());
}

#[test]
fn garbage_during_a_call_is_survived() {
    let fake = Fake::new(headset("1,2"));
    let s = Session::new(Box::new(fake.clone()));
    s.comes_up(2);
    {
        let w = fake.world();
        for p in [&[][..], &[SCO], &[SCO, 0, 200, 1], &[0xFF; 27], &[0x33, 0, 1, 1]] {
            w.pc().deliver(3, p);
        }
        for p in [&[][..], &[0x6F], &[0x2C, 0], &[0x2C, 17, 0], &[0x05, 1, 0]] {
            w.pc().deliver(4, p);
        }
    }
    fake.world().frame(&received(24, 9));
    until("the good packet", || s.call.heard.lock().unwrap().iter().any(|p| *p == (vec![9; 24], 0)));
    assert_eq!(s.host.voice_stop(), Ok(()));
    assert!(matches!(s.next(), VoiceEvent::Released));
}

/// The alternate settings chosen, and the streams opened
fn sco_log(usb: &UsbFake) -> Vec<String> {
    usb.state.log().into_iter().filter(|l| l.starts_with("alt 1") || l.starts_with("isoch")).collect()
}

/// hci-transport's USB transport, from the stack to the endpoints
#[test]
fn calls_over_usb() {
    for (codecs, codec, len, alt, packet_len) in [("1", 1, 48, 2, 17), ("1,2", 2, 24, 1, 9)] {
        let usb = UsbFake::new(headset(codecs));
        let s = Session::new(Box::new(usb.clone()));
        assert!(usb.needs.lock().unwrap().as_ref().unwrap().sco);
        let mut calls = vec!["alt 1=0".to_owned()];
        for _ in 0..2 {
            usb.fake.world().headset.heard.clear();
            s.call.heard.lock().unwrap().clear();
            s.comes_up(codec);
            until("the packets ahead", || usb.state.isoch_writes() == AHEAD);
            for n in 1..=60 {
                usb.frame(&received(len, n), packet_len);
                until("the next packet", || {
                    let heard = usb.fake.world().headset.heard.len();
                    heard == AHEAD + usize::from(n) && usb.state.isoch_writes() == AHEAD
                });
            }
            until("packets both ways", || {
                usb.fake.world().headset.heard.len() == AHEAD + 60 && s.call.heard.lock().unwrap().len() == 60
            });
            assert!(in_order(&usb.fake.world(), len.into()));
            // Frames are lost: one packet's start, then whole transfers
            usb.state.push_isoch(usb::SCO_IN, vec![Err(-1), Ok(vec![1; packet_len]), Ok(vec![1; packet_len])]);
            for _ in 0..5 {
                usb.state.push_isoch(usb::SCO_IN, vec![Err(-1); 3]);
            }
            usb.frame(&received(len, 77), packet_len);
            until("the audio after the gap", || {
                s.call.heard.lock().unwrap().last() == Some(&(vec![77; len.into()], 0))
            });
            assert_eq!(s.host.voice_stop(), Ok(()));
            assert!(matches!(s.next(), VoiceEvent::Released));
            calls.push(format!("alt 1={alt}"));
            calls.push(format!("isoch_in 0x83 8x3x{packet_len}"));
            calls.push("isoch_out 0x03 20x258".into());
            calls.push("alt 1=0".into());
            until("the pipes stopped", || sco_log(&usb) == calls);
        }
        s.host.shutdown();
    }
}

/// The same with a shared radio in between: the stack goes by its count of
/// the packets that are out
#[test]
fn calls_over_a_shared_adapter() {
    for (codecs, codec, len, packet_len) in [("1", 1, 48, 17), ("1,2", 2, 24, 9)] {
        let shared = SharedUsb::new(Behaviour { le: true, ..headset(codecs) });
        let usb = &shared.usb;
        let s = Session::new(Box::new(shared.clone()));
        s.comes_up(codec);
        until("the pipes", || sco_log(usb).last().is_some_and(|l| l.starts_with("isoch_out")));
        let sent = || (usb.fake.world().headset.heard.len(), usb.state.isoch_writes());
        for n in 1..=60 {
            until("a packet on its way", || sent().1 > 0);
            let (heard, waiting) = sent();
            usb.frame(&received(len, n), packet_len);
            until("it is out", || sent().0 > heard || sent().1 < waiting);
        }
        until("the received audio", || s.call.heard.lock().unwrap().len() == 60);
        // The stack fills the controller's packets, and the broker cuts them
        // to what USB carries at a time: nothing is lost in between
        let heard = usb.fake.world().headset.heard.clone();
        assert!(heard.len() > 40 && heard.iter().all(|p| p.len() == usize::from(len)), "{}", heard.len());
        assert!(heard.concat().iter().enumerate().all(|(at, b)| usize::from(*b) == at / 60 + 1));
        assert_eq!(s.call.heard.lock().unwrap()[41], (vec![42; len.into()], 0));
        assert_eq!(s.host.voice_stop(), Ok(()));
        assert!(matches!(s.next(), VoiceEvent::Released));
        until("the pipes stopped", || sco_log(usb).last().is_some_and(|l| l == "alt 1=0"));
        s.host.shutdown();
    }
}

#[test]
fn usb_without_room_for_voice() {
    // A link that has no isochronous transfers: known before any call
    let usb = UsbFake { isochronous: false, ..UsbFake::new(headset("1,2")) };
    let s = Session::new(Box::new(usb.clone()));
    assert_eq!(s.host.voice_check(), Err(HostError::Refused(NO_SCO_PATH)));
    assert_eq!(sco_log(&usb), Vec::<String>::new());
    drop(s);
    // The same for a link that cannot serve the adapter's endpoints (macOS)
    let usb = UsbFake::new(headset("1,2"));
    *usb.state.refused_interval.lock().unwrap() = Some(1);
    let s = Session::new(Box::new(usb.clone()));
    assert_eq!(s.host.voice_check(), Err(HostError::Refused(NO_SCO_PATH)));
    assert_eq!(sco_log(&usb), Vec::<String>::new());
    drop(s);
    // The bus has no bandwidth left: the voice link is closed again
    let usb = UsbFake::new(headset("1,2"));
    let s = Session::new(Box::new(usb.clone()));
    usb.state.refused_alts.lock().unwrap().push(1);
    s.fails();
    assert!(!usb.fake.world().headset.audio);
    usb.state.refused_alts.lock().unwrap().clear();
    s.comes_up(2);
}

const BROADCOM: u16 = 0x000F;
const INTEL: u16 = 0x0002;
const SCO_OVER_USB: [u8; 8] = [0x1C, 0xFC, 5, 1, 0, 0, 0, 0];

#[test]
fn a_broadcom_adapter_is_told_once_per_start_that_voice_goes_over_usb() {
    let usb = UsbFake::new(Behaviour { company: BROADCOM, ..headset("1,2") });
    for starts in 1..=2 {
        usb.fake.world().commands.clear();
        let s = Session::new(Box::new(usb.clone()));
        for _ in 0..2 {
            s.comes_up(2);
            assert_eq!(s.host.voice_stop(), Ok(()));
            assert!(matches!(s.next(), VoiceEvent::Released));
        }
        let w = usb.fake.world();
        assert_eq!(w.vendor_commands, vec![SCO_OVER_USB.to_vec(); starts]);
        // Before the first Setup Synchronous Connection
        let at = |opcode| w.commands.iter().position(|&c| c == opcode).unwrap();
        assert!(at(0xFC1C) < at(0x0428));
        drop(w);
        s.host.shutdown();
    }
}

#[test]
fn others_are_told_nothing_about_voice() {
    let sent = |transport: Box<dyn TransportSource>, fake: &Fake, config: HostConfig| {
        let host = StackHost::start(config, transport, Arc::default()).unwrap();
        // Answered after all that went out at the start
        assert!(host.controller_responds(Duration::from_secs(5)));
        host.shutdown();
        std::mem::take(&mut fake.world().vendor_commands)
    };
    let usb = |company| UsbFake::new(Behaviour { company, ..headset("1,2") });
    let none = Vec::<Vec<u8>>::new();
    // Another maker's controller
    let other = usb(INTEL);
    assert_eq!(sent(Box::new(other.clone()), &other.fake, with_voice()), none);
    // The voice role is off
    let off = usb(BROADCOM);
    assert_eq!(sent(Box::new(off.clone()), &off.fake, config()), none);
    // A link without isochronous transfers
    let no_pipes = UsbFake { isochronous: false, ..usb(BROADCOM) };
    assert_eq!(sent(Box::new(no_pipes.clone()), &no_pipes.fake, with_voice()), none);
    // Over TCP
    let tcp = Fake::new(Behaviour { company: BROADCOM, sco: true, ..paired() });
    assert_eq!(sent(Box::new(tcp.clone()), &tcp, HostConfig { voice: true, ..config() }), none);
    // With all of it right, the command goes out
    let right = usb(BROADCOM);
    assert_eq!(sent(Box::new(right.clone()), &right.fake, with_voice()), [SCO_OVER_USB]);
}
