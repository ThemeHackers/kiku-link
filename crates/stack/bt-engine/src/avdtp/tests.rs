use bt_proto::avdtp::{error, signal};

use super::*;

const T0: Time = Time::ZERO;
const SBC: [u8; 4] = [0x21, 0x15, 2, 53];
const ALL: [u8; 4] = [0xFF, 0xFF, 2, 53];

fn session() -> Session {
    let local = vec![
        LocalEndpoint { codec_type: 0, info: ALL.to_vec() },
        LocalEndpoint { codec_type: 0xFF, info: vec![1, 0, 0, 0, 2, 0, 0xF0] },
    ];
    Session::new(local, 672)
}

fn config() -> StreamConfig {
    StreamConfig { local_seid: 1, remote_seid: 5, codec_type: 0, info: SBC.to_vec(), delay_reporting: false }
}

#[derive(Debug, PartialEq, Eq)]
enum Out {
    /// (signal, data)
    Command(u8, Vec<u8>),
    /// (kind, signal, data)
    Answer(MessageKind, u8, Vec<u8>),
    OpenMedia,
    CloseMedia,
    Event(SessionEvent),
}
use Out::{Answer, CloseMedia, Command, Event, OpenMedia};

fn out(s: &mut Session) -> Vec<Out> {
    let mut a = Assembler::default();
    let mut all = Vec::new();
    while let Some(o) = s.next_output() {
        all.push(match o {
            Output::Send(p) => {
                let Some(m) = a.push(&p).unwrap() else { continue };
                if m.kind == MessageKind::Command {
                    Command(m.signal, m.data)
                } else {
                    Answer(m.kind, m.signal, m.data)
                }
            }
            Output::OpenMedia => OpenMedia,
            Output::CloseMedia => CloseMedia,
            Output::Event(e) => Event(e),
        });
    }
    all
}

fn message(s: &mut Session, label: u8, kind: MessageKind, signal: u8, data: &[u8]) -> Vec<Out> {
    for p in (Message { label, kind, signal, data: data.to_vec() }).packets(48) {
        s.on_packet(T0, &p);
    }
    out(s)
}

/// The answer to the command under way
fn answer(s: &mut Session, kind: MessageKind, data: &[u8]) -> Vec<Out> {
    let p = s.pending.as_ref().expect("no command under way");
    let (label, signal) = (p.label, p.signal);
    message(s, label, kind, signal, data)
}

fn ok(s: &mut Session) -> Vec<Out> {
    answer(s, MessageKind::Accept, &[])
}

/// A command of the device
fn command(s: &mut Session, signal: u8, data: &[u8]) -> Vec<Out> {
    message(s, 9, MessageKind::Command, signal, data)
}

fn accepted(signal: u8) -> Out {
    Answer(MessageKind::Accept, signal, vec![])
}

fn rejected(signal: u8, data: &[u8]) -> Vec<Out> {
    vec![Answer(MessageKind::Reject, signal, data.to_vec())]
}

fn failed(step: Step, code: u8) -> Out {
    Event(SessionEvent::Failed(step, Failure::Rejected(code)))
}

fn opened(by_device: bool, config: StreamConfig) -> Out {
    Event(SessionEvent::Opened { config, mtu: 895, by_device })
}

const SET: [u8; 12] = [5 << 2, 1 << 2, 1, 0, 7, 6, 0, 0, 0x21, 0x15, 2, 53];
/// The device's own: our SEID 1, its SEID 5
const DEVICE_SET: [u8; 12] = [1 << 2, 5 << 2, 1, 0, 7, 6, 0, 0, 0x21, 0x15, 2, 53];

fn open() -> Session {
    let mut s = session();
    s.configure(T0, config());
    assert_eq!(out(&mut s), [Command(signal::SET_CONFIGURATION, SET.to_vec())]);
    assert_eq!(ok(&mut s), [Command(signal::OPEN, vec![5 << 2])]);
    assert_eq!(ok(&mut s), [OpenMedia]);
    s.on_media_open(895);
    assert_eq!(out(&mut s), [opened(false, config())]);
    s
}

fn streaming() -> Session {
    let mut s = open();
    s.start(T0);
    assert_eq!(out(&mut s), [Command(signal::START, vec![5 << 2])]);
    assert_eq!(ok(&mut s), [Event(SessionEvent::Started { by_device: false })]);
    assert!(s.is_streaming());
    s
}

#[test]
fn a_stream_from_configuration_to_close() {
    let mut s = streaming();
    assert_eq!(s.rtp_header(0, false)[..4], [0x80, 96, 0, 0]);
    assert_eq!(s.rtp_header(128, false)[2..8], [0, 1, 0, 0, 0, 128]);
    s.suspend(T0);
    assert_eq!(out(&mut s), [Command(signal::SUSPEND, vec![5 << 2])]);
    assert_eq!(ok(&mut s), [Event(SessionEvent::Suspended { by_device: false })]);
    s.close(T0);
    assert_eq!(out(&mut s), [Command(signal::CLOSE, vec![5 << 2])]);
    assert_eq!(ok(&mut s), [CloseMedia]);
    s.on_media_closed(T0);
    assert_eq!(out(&mut s), [Event(SessionEvent::Closed { by_device: false })]);
    assert!(!s.has_stream());
    assert_eq!(s.next_timeout(), None);
}

#[test]
fn capabilities_are_collected_from_every_sink() {
    let mut s = session();
    s.discover(T0, true);
    assert_eq!(out(&mut s), [Command(signal::DISCOVER, vec![])]);
    // 1: a sink, 2: a source, 3: a video sink, 4: a sink in use, 1 again,
    // 6 and 7: sinks
    let seps = [1 << 2, 8, 2 << 2, 0, 3 << 2, 0x18, 4 << 2 | 2, 8, 1 << 2, 8, 6 << 2, 8, 7 << 2, 8];
    let all = signal::GET_ALL_CAPABILITIES;
    assert_eq!(answer(&mut s, MessageKind::Accept, &seps), [Command(all, vec![4])]);
    let sbc = [1, 0, 7, 6, 0, 0, 0xFF, 0xFF, 2, 53, 4, 2, 2, 0, 8, 0];
    assert_eq!(answer(&mut s, MessageKind::Accept, &sbc), [Command(all, vec![16])]);
    // Too old for it: asked the other way from now on
    let old = signal::GET_CAPABILITIES;
    assert_eq!(answer(&mut s, MessageKind::GeneralReject, &[]), [Command(old, vec![16])]);
    let aac = [1, 0, 7, 8, 0, 2, 0x80, 1, 0x8C, 0x83, 0xE8, 0];
    assert_eq!(answer(&mut s, MessageKind::Accept, &aac), [Command(old, vec![24])]);
    // One refuses, one answers nonsense: left out
    assert_eq!(answer(&mut s, MessageKind::Reject, &[error::BAD_ACP_SEID]), [Command(old, vec![28])]);
    let found = answer(&mut s, MessageKind::Accept, &[7, 200, 1]);
    let [Event(SessionEvent::Discovered(found))] = &found[..] else { panic!("{found:?}") };
    let seen: Vec<_> = found.iter().map(|e| (e.seid, e.in_use, e.codec_type, e.delay_reporting)).collect();
    assert_eq!(seen, [(1, false, 0, true), (4, true, 2, false)]);
    assert_eq!(found[0].info, ALL);
    assert!(found[0].content_protection && !found[1].content_protection);
}

#[test]
fn all_62_endpoints_are_listed() {
    let mut s = session();
    s.discover(T0, false);
    out(&mut s);
    let seps: Vec<u8> = (1..=62).flat_map(|i| [i << 2, 8]).collect();
    let mut o = answer(&mut s, MessageKind::Accept, &seps);
    for seid in 1..=62u8 {
        assert_eq!(o, [Command(signal::GET_CAPABILITIES, vec![seid << 2])]);
        o = answer(&mut s, MessageKind::Accept, &[1, 0, 7, 6, 0, 0, 0xFF, 0xFF, 2, 53]);
    }
    assert!(matches!(&o[..], [Event(SessionEvent::Discovered(found))] if found.len() == 62));
}

#[test]
fn discovery_fails_with_the_device() {
    let mut s = session();
    s.discover(T0, true);
    out(&mut s);
    assert_eq!(answer(&mut s, MessageKind::Reject, &[0x11]), [failed(Step::Discover, 0x11)]);
    s.discover(T0, true);
    out(&mut s);
    s.on_timeout(s.next_timeout().unwrap());
    assert_eq!(out(&mut s), [Event(SessionEvent::Failed(Step::Discover, Failure::NoAnswer))]);
}

#[test]
fn only_the_right_answer_ends_a_wait() {
    let mut s = session();
    s.configure(T0, config());
    out(&mut s);
    ok(&mut s);
    // OPEN is under way: a stray reject of another signal, another label
    let label = s.pending.as_ref().unwrap().label;
    let stray = |signal| [Event(SessionEvent::Stray { signal, awaited: signal::OPEN })];
    let o = message(&mut s, label, MessageKind::Reject, signal::SET_CONFIGURATION, &[7, 0x29]);
    assert_eq!(o, stray(signal::SET_CONFIGURATION));
    assert_eq!(message(&mut s, label ^ 1, MessageKind::Accept, signal::OPEN, &[]), stray(signal::OPEN));
    assert_eq!(ok(&mut s), [OpenMedia]);
}

#[test]
fn refusals_at_every_step() {
    let mut s = session();
    s.configure(T0, config());
    out(&mut s);
    let o = answer(&mut s, MessageKind::Reject, &[7, error::UNSUPPORTED_CONFIGURATION]);
    assert_eq!(o, [failed(Step::Configure, 0x29)]);
    assert!(!s.has_stream());

    s.configure(T0, config());
    out(&mut s);
    ok(&mut s);
    let o = answer(&mut s, MessageKind::Reject, &[error::BAD_STATE]);
    assert_eq!(o, [failed(Step::Configure, 0x31), Command(signal::ABORT, vec![20])]);
    assert_eq!(ok(&mut s), [CloseMedia, Event(SessionEvent::Closed { by_device: false })]);

    let mut s = open();
    s.start(T0);
    out(&mut s);
    assert_eq!(answer(&mut s, MessageKind::Reject, &[20, 0x31]), [failed(Step::Start, 0x31)]);
    let mut s = streaming();
    s.suspend(T0);
    out(&mut s);
    assert_eq!(answer(&mut s, MessageKind::Reject, &[20, 0x31]), [failed(Step::Suspend, 0x31)]);
    assert!(s.is_streaming());
    // A refused CLOSE becomes an ABORT, and that ends it whatever the answer
    s.close(T0);
    out(&mut s);
    assert_eq!(answer(&mut s, MessageKind::Reject, &[0x31]), [Command(signal::ABORT, vec![20])]);
    assert_eq!(answer(&mut s, MessageKind::GeneralReject, &[]), [CloseMedia]);
}

#[test]
fn a_silent_device_is_given_up_at_every_step() {
    let mut s = session();
    let timeout = |s: &mut Session| {
        let t = s.next_timeout().unwrap();
        s.on_timeout(t);
        out(s)
    };
    s.configure(T0, config());
    out(&mut s);
    let gone = |step| Event(SessionEvent::Failed(step, Failure::NoAnswer));
    assert_eq!(timeout(&mut s), [gone(Step::Configure), Command(signal::ABORT, vec![20])]);
    assert_eq!(timeout(&mut s), [CloseMedia, Event(SessionEvent::Closed { by_device: false })]);
    let mut s = open();
    s.start(T0);
    out(&mut s);
    assert_eq!(timeout(&mut s), [gone(Step::Start)]);
    let mut s = streaming();
    s.close(T0);
    out(&mut s);
    assert_eq!(timeout(&mut s), [Command(signal::ABORT, vec![20])]);
    assert_eq!(timeout(&mut s), [CloseMedia]);
}

#[test]
fn a_media_channel_that_fails() {
    let mut s = session();
    s.configure(T0, config());
    out(&mut s);
    ok(&mut s);
    ok(&mut s);
    s.on_media_closed(T0);
    let failure = Event(SessionEvent::Failed(Step::Configure, Failure::MediaChannel));
    assert_eq!(out(&mut s), [failure, Command(signal::ABORT, vec![20])]);
    // Closed without a CLOSE while it plays
    let mut s = streaming();
    s.on_media_closed(T0);
    assert_eq!(out(&mut s), [Event(SessionEvent::Closed { by_device: true })]);
}

#[test]
fn another_configuration_closes_the_stream_first() {
    let mut s = streaming();
    let next = StreamConfig { remote_seid: 6, ..config() };
    s.configure(T0, next.clone());
    assert_eq!(out(&mut s), [Command(signal::CLOSE, vec![20])]);
    assert_eq!(ok(&mut s), [CloseMedia]);
    s.on_media_closed(T0);
    let mut set = SET.to_vec();
    set[0] = 6 << 2;
    assert_eq!(out(&mut s), [Command(signal::SET_CONFIGURATION, set)]);
    ok(&mut s);
    ok(&mut s);
    s.on_media_open(895);
    assert_eq!(out(&mut s), [opened(false, next)]);
}

#[test]
fn what_does_not_fit_the_state_is_refused_here() {
    let mut s = session();
    s.start(T0);
    s.suspend(T0);
    s.configure(T0, StreamConfig { local_seid: 3, ..config() });
    let bad = |step| Event(SessionEvent::Failed(step, Failure::BadState));
    assert_eq!(out(&mut s), [bad(Step::Start), bad(Step::Suspend), bad(Step::Configure)]);
    s.close(T0);
    assert_eq!(out(&mut s), [Event(SessionEvent::Closed { by_device: false })]);
}

#[test]
fn the_device_sets_up_the_stream() {
    let mut s = session();
    assert_eq!(
        command(&mut s, signal::DISCOVER, &[]),
        [Answer(MessageKind::Accept, signal::DISCOVER, vec![4, 0, 8, 0])]
    );
    let caps = vec![1, 0, 7, 6, 0, 0, 0xFF, 0xFF, 2, 53];
    let o = command(&mut s, signal::GET_CAPABILITIES, &[4]);
    assert_eq!(o, [Answer(MessageKind::Accept, signal::GET_CAPABILITIES, caps.clone())]);
    let o = command(&mut s, signal::GET_ALL_CAPABILITIES, &[4]);
    assert_eq!(o, [Answer(MessageKind::Accept, signal::GET_ALL_CAPABILITIES, [&caps[..], &[8, 0]].concat())]);
    assert_eq!(command(&mut s, signal::SET_CONFIGURATION, &DEVICE_SET), [accepted(3)]);
    let o = command(&mut s, signal::GET_CONFIGURATION, &[4]);
    assert_eq!(o, [Answer(MessageKind::Accept, 4, DEVICE_SET[2..].to_vec())]);
    assert_eq!(command(&mut s, signal::OPEN, &[4]), [accepted(6)]);
    assert!(s.expects_media());
    s.on_media_open(895);
    assert_eq!(out(&mut s), [opened(true, config())]);
    let o = command(&mut s, signal::DELAY_REPORT, &[4, 0x05, 0xDC]);
    assert_eq!(o, [accepted(13), Event(SessionEvent::Delay(1500))]);
    let o = command(&mut s, signal::START, &[4]);
    assert_eq!(o, [accepted(7), Event(SessionEvent::Started { by_device: true })]);
    let o = command(&mut s, signal::SUSPEND, &[4]);
    assert_eq!(o, [accepted(9), Event(SessionEvent::Suspended { by_device: true })]);
    assert_eq!(command(&mut s, signal::CLOSE, &[4]), [accepted(8)]);
    s.on_media_closed(T0);
    assert_eq!(out(&mut s), [Event(SessionEvent::Closed { by_device: true })]);
}

#[test]
fn the_device_may_set_up_the_stream_during_our_discovery() {
    let mut s = session();
    s.discover(T0, true);
    out(&mut s);
    command(&mut s, signal::SET_CONFIGURATION, &DEVICE_SET);
    command(&mut s, signal::OPEN, &[4]);
    s.on_media_open(895);
    assert_eq!(out(&mut s), [opened(true, config())]);
    assert_eq!(command(&mut s, signal::START, &[4]), [accepted(7), Event(SessionEvent::Started { by_device: true })]);
    answer(&mut s, MessageKind::Accept, &[20, 8]);
    let o = answer(&mut s, MessageKind::Accept, &[1, 0, 7, 6, 0, 0, 0xFF, 0xFF, 2, 53]);
    assert!(matches!(&o[..], [Event(SessionEvent::Discovered(f))] if f.len() == 1));
    assert!(s.is_streaming());
}

#[test]
fn the_endpoint_of_the_devices_own_stream_is_not_in_use_by_another() {
    let mut s = session();
    s.discover(T0, true);
    out(&mut s);
    command(&mut s, signal::SET_CONFIGURATION, &DEVICE_SET);
    // 5 is the stream's, 6 plays for a phone
    answer(&mut s, MessageKind::Accept, &[5 << 2 | 2, 8, 6 << 2 | 2, 8]);
    let sbc = [1, 0, 7, 6, 0, 0, 0xFF, 0xFF, 2, 53];
    answer(&mut s, MessageKind::Accept, &sbc);
    let found = answer(&mut s, MessageKind::Accept, &sbc);
    let [Event(SessionEvent::Discovered(found))] = &found[..] else { panic!("{found:?}") };
    assert_eq!(found.iter().map(|e| (e.seid, e.in_use)).collect::<Vec<_>>(), [(5, false), (6, true)]);
}

#[test]
fn rejects_name_what_is_wrong() {
    let mut s = session();
    let set = |change: &dyn Fn(&mut Vec<u8>)| {
        let mut v = DEVICE_SET.to_vec();
        change(&mut v);
        v
    };
    let cases: Vec<(u8, Vec<u8>, Vec<u8>)> = vec![
        (signal::GET_CAPABILITIES, vec![3 << 2], vec![0x12]),
        (signal::GET_CAPABILITIES, vec![0], vec![0x12]),
        (signal::GET_CAPABILITIES, vec![], vec![0x11]),
        (signal::GET_CONFIGURATION, vec![4], vec![0x14]),
        (signal::SET_CONFIGURATION, vec![4], vec![0, 0x11]),
        (signal::SET_CONFIGURATION, set(&|v| v[0] = 9 << 2), vec![0, 0x12]),
        // Another codec, a cut capability, content protection
        (signal::SET_CONFIGURATION, set(&|v| v[7] = 2), vec![7, 0x29]),
        (signal::SET_CONFIGURATION, set(&|v| v.truncate(9)), vec![0, 0x18]),
        (signal::SET_CONFIGURATION, set(&|v| v.extend([4, 2, 2, 0])), vec![4, 0x29]),
        (signal::OPEN, vec![4], vec![0x31]),
        (signal::START, vec![4], vec![4, 0x31]),
        (signal::START, vec![9 << 2], vec![9 << 2, 0x12]),
        (signal::SUSPEND, vec![4], vec![4, 0x31]),
        (signal::CLOSE, vec![4], vec![0x31]),
        (signal::RECONFIGURE, vec![4], vec![0, 0x19]),
        (signal::SECURITY_CONTROL, vec![4], vec![0x19]),
        (signal::DELAY_REPORT, vec![4, 0, 0], vec![0x31]),
        (signal::DELAY_REPORT, vec![4], vec![0x11]),
    ];
    for (signal, data, reject) in cases {
        assert_eq!(command(&mut s, signal, &data), rejected(signal, &reject), "signal {signal} {data:?}");
    }
    assert_eq!(command(&mut s, 0x3E, &[]), [Answer(MessageKind::GeneralReject, 0x3E, vec![])]);
    // ABORT of an endpoint that is not there gets no answer
    assert_eq!(command(&mut s, signal::ABORT, &[9 << 2]), []);
    assert_eq!(command(&mut s, signal::ABORT, &[4]), [accepted(10)]);
    // Both configure at once: ours goes on
    s.configure(T0, config());
    out(&mut s);
    assert_eq!(command(&mut s, signal::SET_CONFIGURATION, &DEVICE_SET), rejected(3, &[0, 0x13]));
}

#[test]
fn a_refusal_is_told_with_its_signal_and_side() {
    let mut s = session();
    s.configure(T0, config());
    out(&mut s);
    assert_eq!(s.take_refusal(), None);
    answer(&mut s, MessageKind::Reject, &[7, error::UNSUPPORTED_CONFIGURATION]);
    let refusal = |signal, code, by_us| Some(Refusal { signal, code, by_us });
    assert_eq!(s.take_refusal(), refusal(signal::SET_CONFIGURATION, 0x29, false));
    assert_eq!(s.take_refusal(), None);
    command(&mut s, signal::START, &[4]);
    assert_eq!(s.take_refusal(), refusal(signal::START, error::BAD_STATE, true));
    command(&mut s, 0x3E, &[]);
    assert_eq!(s.take_refusal(), refusal(0x3E, error::NOT_SUPPORTED_COMMAND, true));
    // A device that knows only GET_CAPABILITIES is asked with that
    s.discover(T0, true);
    out(&mut s);
    answer(&mut s, MessageKind::Accept, &[1 << 2, 8]);
    assert_eq!(s.pending.as_ref().map(|p| p.signal), Some(signal::GET_ALL_CAPABILITIES));
    answer(&mut s, MessageKind::GeneralReject, &[]);
    assert_eq!(s.pending.as_ref().map(|p| p.signal), Some(signal::GET_CAPABILITIES));
    assert_eq!(s.take_refusal(), None);
}

#[test]
fn both_ask_for_the_same_at_once() {
    let mut s = open();
    s.start(T0);
    out(&mut s);
    let o = command(&mut s, signal::START, &[4]);
    assert_eq!(o, [accepted(7), Event(SessionEvent::Started { by_device: true })]);
    // The refusal of ours changes nothing
    assert_eq!(answer(&mut s, MessageKind::Reject, &[20, 0x31]), []);
    assert!(s.is_streaming());
    s.close(T0);
    out(&mut s);
    assert_eq!(command(&mut s, signal::CLOSE, &[4]), [accepted(8)]);
    s.on_media_closed(T0);
    assert_eq!(out(&mut s), [Event(SessionEvent::Closed { by_device: true })]);
}

#[test]
fn a_device_that_does_not_open_or_close_its_media_channel() {
    let mut s = session();
    command(&mut s, signal::SET_CONFIGURATION, &DEVICE_SET);
    command(&mut s, signal::OPEN, &[4]);
    s.on_timeout(DEVICE_MEDIA_TIMEOUT);
    assert_eq!(out(&mut s), [Command(signal::ABORT, vec![20])]);
    let mut s = streaming();
    assert_eq!(command(&mut s, signal::ABORT, &[4]), [accepted(10)]);
    s.on_timeout(DEVICE_MEDIA_TIMEOUT);
    assert_eq!(out(&mut s), [CloseMedia]);
}

#[test]
fn garbage_is_survived() {
    let mut x = 7u32;
    let mut s = session();
    for n in 0..30_000 {
        let mut p: Vec<u8> = (0..n % 20)
            .map(|_| {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (x >> 24) as u8
            })
            .collect();
        if p.len() > 3 {
            p[1] %= 14;
            p[2] = 4;
        }
        s.on_packet(T0, &p);
        match n % 97 {
            0 => s.configure(T0, config()),
            30 => s.on_media_open(100),
            50 => s.start(T0),
            60 => s.on_media_closed(T0),
            70 => s.discover(T0, true),
            _ => {}
        }
        while s.next_output().is_some() {}
    }
}

#[test]
fn a_sink_takes_the_devices_stream() {
    let mut s = Session::sink(session().local, 672);
    // Two audio sinks, neither in use
    assert_eq!(
        command(&mut s, signal::DISCOVER, &[]),
        [Answer(MessageKind::Accept, signal::DISCOVER, vec![4, 8, 8, 8])]
    );
    // Its delay is not offered, and not taken as asked for
    let caps = vec![1, 0, 7, 6, 0, 0, 0xFF, 0xFF, 2, 53];
    assert_eq!(
        command(&mut s, signal::GET_ALL_CAPABILITIES, &[4]),
        [Answer(MessageKind::Accept, signal::GET_ALL_CAPABILITIES, caps)]
    );
    let delay = [&DEVICE_SET[..], &[8, 0]].concat();
    assert_eq!(
        command(&mut s, signal::SET_CONFIGURATION, &delay),
        rejected(signal::SET_CONFIGURATION, &[8, error::UNSUPPORTED_CONFIGURATION])
    );
    let set = command(&mut s, signal::SET_CONFIGURATION, &DEVICE_SET);
    assert_eq!(set, [accepted(signal::SET_CONFIGURATION), Event(SessionEvent::Configured(config()))]);
    assert_eq!(command(&mut s, signal::OPEN, &[4]), [accepted(signal::OPEN)]);
    assert!(s.expects_media());
    s.on_media_open(895);
    assert_eq!(out(&mut s), [opened(true, config())]);
    let started = Event(SessionEvent::Started { by_device: true });
    assert_eq!(command(&mut s, signal::START, &[4]), [accepted(signal::START), started]);
    // The channel goes without a word: the endpoint is free again
    s.on_media_closed(T0);
    assert_eq!(out(&mut s), [Event(SessionEvent::Closed { by_device: true })]);
    assert_eq!(command(&mut s, signal::SET_CONFIGURATION, &DEVICE_SET).len(), 2);
}
