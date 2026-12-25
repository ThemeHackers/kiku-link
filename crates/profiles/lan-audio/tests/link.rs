//! Sender to receiver over 127.0.0.1, as two PCs would do it: discovery,
//! pairing with the code the receiver shows, then a known ramp arrives in
//! order and intact over the encrypted session, the sender sees the
//! reports, the receiver the name, and the peer leaves after the sender
//! stops. The microphone goes back to the sender that asks for it.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use audio_capture::{Format, SampleFormat, Sink};
use lan_audio::{
    Identity, MicHandler, PairError, Pairing, PairingClosed, PairingEvent, PeerHandler, Receiver, ReceiverConfig,
    Sender, SenderConfig,
};

#[derive(Debug, Default)]
struct Collected {
    joined: Vec<(usize, u32)>,
    left: Vec<usize>,
    /// Each packet's frames, as they arrived
    packets: Vec<Vec<[i16; 2]>>,
}

struct Collector(Arc<Mutex<Collected>>);

impl PeerHandler for Collector {
    fn joined(&mut self, slot: usize, rate: u32) {
        self.0.lock().unwrap().joined.push((slot, rate));
    }
    fn audio(&mut self, slot: usize, rate: u32, pcm: &[i16]) {
        assert_eq!((slot, rate), (0, 48_000));
        self.0.lock().unwrap().packets.push(pcm.as_chunks::<2>().0.to_vec());
    }
    fn left(&mut self, slot: usize) {
        self.0.lock().unwrap().left.push(slot);
    }
}

/// Ignores the audio
struct Quiet;

impl PeerHandler for Quiet {
    fn joined(&mut self, _: usize, _: u32) {}
    fn audio(&mut self, _: usize, _: u32, _: &[i16]) {}
    fn left(&mut self, _: usize) {}
}

/// For [`wait_for`] and the calls that return once answered: far longer than
/// any of it takes, so only a hang reaches it. No test measures time by it.
const LIMIT: Duration = Duration::from_secs(20);

fn wait_for(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + limit;
    while Instant::now() < end {
        if done() {
            return true;
        }
        thread::sleep(Duration::from_millis(20));
    }
    done()
}

/// Every test's PCs are on this PC: loopback sockets only (no firewall
/// prompt for the test build)
fn receiving_pc() -> Identity {
    lan_audio::set_loopback_only();
    Identity { id: [0xA1; 16], name: "Living room".into() }
}

fn sending_pc(n: u8) -> Identity {
    lan_audio::set_loopback_only();
    Identity { id: [n; 16], name: format!("Desk PC {n}") }
}

fn local(receiver: &Receiver) -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], receiver.local_port()))
}

/// Pairs `me` with the receiver through its code; both sides' pairings
fn pair_with(receiver: &Receiver, me: &Identity) -> (Pairing, Pairing) {
    let code = receiver.open_pairing();
    let found = lan_audio::find(receiver.local_port(), &receiving_pc().id, &[local(receiver)], LIMIT).expect("found");
    assert!(found.pairing_open && found.name == "Living room");
    let ours = lan_audio::pair(local(receiver), me, found.id, &code.code, LIMIT).unwrap();
    let mut theirs = None;
    assert!(wait_for(LIMIT, || {
        for e in receiver.take_pairing_events() {
            if let PairingEvent::Paired(p) = e {
                theirs = Some(p);
            }
        }
        theirs.is_some()
    }));
    let theirs = theirs.unwrap();
    assert_eq!((theirs.peer_id, theirs.name.as_str(), theirs.key), (me.id, me.name.as_str(), ours.key));
    assert_eq!((ours.peer_id, ours.name.as_str()), (receiving_pc().id, "Living room"));
    // Closed after the pairing
    assert!(wait_for(LIMIT, || receiver.pairing().is_none()));
    (ours, theirs)
}

/// A ramp in 10 ms blocks at about real time until told to stop: left =
/// frame number, right = its complement (both wrapping)
fn feed_ramp(mut sink: lan_audio::CaptureSink, stop: Arc<AtomicBool>) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let format = Format { sample_rate: 48_000, channels: 2, sample_format: SampleFormat::I16 };
        let mut n: u16 = 0;
        let mut block = Vec::with_capacity(480 * 4);
        while !stop.load(Ordering::Relaxed) {
            block.clear();
            for _ in 0..480 {
                block.extend_from_slice(&(n as i16).to_le_bytes());
                block.extend_from_slice(&(!n as i16).to_le_bytes());
                n = n.wrapping_add(1);
            }
            sink.audio(&block, 480, format);
            thread::sleep(Duration::from_millis(10));
        }
    })
}

#[test]
fn paired_ramp_arrives_in_order() {
    let collected = Arc::new(Mutex::new(Collected::default()));
    let config = ReceiverConfig { port: 0, me: receiving_pc(), pairings: Vec::new() };
    let receiver = Receiver::start(config, Box::new(Collector(collected.clone()))).unwrap();
    let me = sending_pc(1);
    let (pairing, _) = pair_with(&receiver, &me);

    let config = SenderConfig { target: local(&receiver), me, pairing, want_mic: false };
    let (sender, sink) = Sender::start(config, None).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let feeder = feed_ramp(sink, stop.clone());

    assert!(wait_for(LIMIT, || sender.stats().answered), "no report: {:?}", sender.stats());
    assert!(
        wait_for(LIMIT, || receiver.peers().iter().any(|p| p.name == "Desk PC 1")),
        "no name: {:?}",
        receiver.peers()
    );
    // The report and the name come at the receiver's next tick, which may
    // follow the first packet at once: the packets are waited for themselves
    let arrived = || collected.lock().unwrap().packets.len();
    assert!(wait_for(LIMIT, || arrived() >= 10), "only {} packets: {:?}", arrived(), sender.stats());
    let stats = sender.stats();
    assert!(stats.connected && stats.packets > 0, "{stats:?}");
    assert_eq!((stats.send_errors, stats.unsupported_format, stats.rejected), (0, false, 0));
    assert!(collected.lock().unwrap().left.is_empty());
    // On a fast machine the session is up before much audio has crossed
    assert!(
        wait_for(Duration::from_secs(3), || collected.lock().unwrap().packets.len() >= 10),
        "only {} packets",
        collected.lock().unwrap().packets.len()
    );

    // The sender stops while the capture still delivers: its goodbye frees
    // the slot at once
    drop(sender);
    assert!(
        wait_for(LIMIT, || collected.lock().unwrap().left == [0]),
        "peer did not leave: {:?}",
        collected.lock().unwrap().left
    );
    stop.store(true, Ordering::Relaxed);
    feeder.join().unwrap();
    assert!(wait_for(LIMIT, || receiver.peers().is_empty()));
    let rs = receiver.stats();
    assert_eq!((rs.malformed, rs.unauthenticated, rs.replayed), (0, 0, 0), "{rs:?}");

    let c = collected.lock().unwrap();
    // Once, in the first slot. The rate is 0 if the session was up before
    // the capture's first block; each packet's own is checked as it arrives.
    assert!(matches!(c.joined[..], [(0, 0 | 48_000)]), "{:?}", c.joined);
    // Each packet is 5 ms of the ramp; packets follow each other (a lost
    // one on a loaded machine shows as a forward jump, never a step back).
    // Audio before the session was set up was not sent: the first packet
    // may start anywhere.
    let mut expected: Option<u16> = None;
    for (i, p) in c.packets.iter().enumerate() {
        assert_eq!(p.len(), 240, "packet {i}");
        let start = p[0][0] as u16;
        if let Some(e) = expected {
            let jump = start.wrapping_sub(e);
            // Forward: less than half of the counter's range
            assert!(jump.is_multiple_of(240) && jump < 1 << 15, "packet {i} starts at {start}, expected {e}");
        }
        for (k, f) in p.iter().enumerate() {
            let v = start.wrapping_add(k as u16);
            assert_eq!(*f, [v as i16, !v as i16], "packet {i} frame {k}");
        }
        expected = Some(start.wrapping_add(240));
    }
}

#[test]
fn an_unpaired_sender_is_not_heard() {
    let collected = Arc::new(Mutex::new(Collected::default()));
    let config = ReceiverConfig { port: 0, me: receiving_pc(), pairings: Vec::new() };
    let receiver = Receiver::start(config, Box::new(Collector(collected.clone()))).unwrap();
    // A key it made up
    let pairing = Pairing { peer_id: receiving_pc().id, name: String::new(), key: [3; 32] };
    let config = SenderConfig { target: local(&receiver), me: sending_pc(2), pairing, want_mic: false };
    let (sender, sink) = Sender::start(config, None).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let feeder = feed_ramp(sink, stop.clone());
    assert!(wait_for(LIMIT, || sender.stats().handshakes >= 2));
    let stats = sender.stats();
    assert!(!stats.connected && !stats.answered && stats.packets == 0, "{stats:?}");
    stop.store(true, Ordering::Relaxed);
    feeder.join().unwrap();
    drop(sender);
    assert!(collected.lock().unwrap().joined.is_empty());
    assert!(wait_for(LIMIT, || receiver.stats().unknown >= 2), "{:?}", receiver.stats());
}

#[test]
fn wrong_codes_close_pairing() {
    let config = ReceiverConfig { port: 0, me: receiving_pc(), pairings: Vec::new() };
    let receiver = Receiver::start(config, Box::new(Quiet)).unwrap();
    let code = receiver.open_pairing();
    let wrong = if code.code == "000000" { "111111" } else { "000000" };
    let me = sending_pc(3);
    let id = receiving_pc().id;
    let target = local(&receiver);
    let t = LIMIT;
    assert_eq!(lan_audio::pair(target, &me, id, "12345", t), Err(PairError::BadCode));
    for _ in 0..lan_audio::MAX_PAIR_FAILURES {
        assert_eq!(lan_audio::pair(target, &me, id, wrong, t), Err(PairError::WrongCode));
    }
    // Closed now: the right code no longer works
    assert_eq!(lan_audio::pair(target, &me, id, &code.code, t), Err(PairError::Closed));
    let events = receiver.take_pairing_events();
    assert!(events.contains(&PairingEvent::Closed(PairingClosed::TooManyAttempts)), "{events:?}");
    assert!(!events.iter().any(|e| matches!(e, PairingEvent::Paired(_))));
    assert!(wait_for(LIMIT, || receiver.pairing().is_none()));
    // Never opened on another receiver: closed at once; a PC not there: no
    // answer
    let other =
        Receiver::start(ReceiverConfig { port: 0, me: receiving_pc(), pairings: Vec::new() }, Box::new(Quiet)).unwrap();
    assert_eq!(lan_audio::pair(local(&other), &me, id, "123456", t), Err(PairError::Closed));
    let nobody = SocketAddr::from(([127, 0, 0, 1], other.local_port()));
    drop(other);
    assert_eq!(lan_audio::pair(nobody, &me, id, "123456", Duration::from_millis(700)), Err(PairError::NoAnswer));
}

#[test]
fn discovery_over_loopback() {
    let config = ReceiverConfig { port: 0, me: receiving_pc(), pairings: Vec::new() };
    let receiver = Receiver::start(config, Box::new(Quiet)).unwrap();
    let port = receiver.local_port();
    let found = lan_audio::probe(&[SocketAddr::from(([127, 0, 0, 1], port))], Duration::from_secs(2));
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].id, found[0].name.as_str(), found[0].pairing_open), ([0xA1; 16], "Living room", false));
    assert_eq!(found[0].addr, SocketAddr::from(([127, 0, 0, 1], port)));
    // Not over ::1: on loopback only the receiver binds 127.0.0.1 alone
    // (dual-stack would mean every address, and the firewall's prompt)
    assert!(
        lan_audio::probe(&[SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, port))], Duration::from_millis(300))
            .is_empty()
    );
    // find returns as soon as the one asked for answers
    let started = Instant::now();
    let f = lan_audio::find(port, &[0xA1; 16], &[SocketAddr::from(([127, 0, 0, 1], port))], LIMIT);
    assert!(f.is_some() && started.elapsed() < LIMIT / 2);

    // A sending PC does not answer probes
    let pairing = Pairing { peer_id: [0xA1; 16], name: String::new(), key: [1; 32] };
    let config =
        SenderConfig { target: SocketAddr::from(([127, 0, 0, 1], 9)), me: sending_pc(4), pairing, want_mic: false };
    let (sender, _sink) = Sender::start(config, None).unwrap();
    let at = SocketAddr::from(([127, 0, 0, 1], sender.local_port()));
    assert!(lan_audio::probe(&[at], Duration::from_millis(500)).is_empty());
}

#[derive(Debug, Default)]
struct MicGot {
    joined: Vec<(u32, u16)>,
    left: usize,
    samples: Vec<i16>,
}

struct MicCollector(Arc<Mutex<MicGot>>);

impl MicHandler for MicCollector {
    fn joined(&mut self, rate: u32, channels: u16) {
        self.0.lock().unwrap().joined.push((rate, channels));
    }
    fn audio(&mut self, rate: u32, channels: u16, pcm: &[i16]) {
        assert_eq!((rate, channels), (16_000, 1));
        self.0.lock().unwrap().samples.extend_from_slice(pcm);
    }
    fn left(&mut self) {
        self.0.lock().unwrap().left += 1;
    }
}

#[test]
fn the_microphone_goes_back_to_the_sender_that_asks() {
    let config = ReceiverConfig { port: 0, me: receiving_pc(), pairings: Vec::new() };
    let receiver = Receiver::start(config, Box::new(Quiet)).unwrap();
    let (asking_pc, quiet_pc) = (sending_pc(5), sending_pc(6));
    let (p_asking, _) = pair_with(&receiver, &asking_pc);
    let (p_quiet, _) = pair_with(&receiver, &quiet_pc);
    let got = Arc::new(Mutex::new(MicGot::default()));
    let quiet_got = Arc::new(Mutex::new(MicGot::default()));
    let target = local(&receiver);
    let (asking, asking_sink) = Sender::start(
        SenderConfig { target, me: asking_pc, pairing: p_asking, want_mic: true },
        Some(Box::new(MicCollector(got.clone()))),
    )
    .unwrap();
    let (quiet, quiet_sink) = Sender::start(
        SenderConfig { target, me: quiet_pc, pairing: p_quiet, want_mic: false },
        Some(Box::new(MicCollector(quiet_got.clone()))),
    )
    .unwrap();
    // Both send audio (silence), so both are in a slot
    let stop = Arc::new(AtomicBool::new(false));
    let feeders = [feed_ramp(asking_sink, stop.clone()), feed_ramp(quiet_sink, stop.clone())];
    let mut feed = receiver.mic_feed().expect("the feed");
    assert!(receiver.mic_feed().is_none(), "taken once");
    assert!(wait_for(LIMIT, || feed.wanted()), "nobody asked: {:?}", receiver.peers());
    // The headset microphone: one second of a 16 kHz mono ramp in 10 ms
    // blocks. Each block is due at its time on the clock, as a capture device
    // delivers it: a sleep may take several times what was asked (macOS
    // timers on a virtual machine), and one sleep per block would then push
    // too little audio. After a long sleep the blocks due meanwhile follow at
    // once.
    const BLOCKS: u32 = 100;
    let mut n: i16 = 0;
    let mut longest_sleep = Duration::ZERO;
    let started = Instant::now();
    for i in 0..BLOCKS {
        let due = started + Duration::from_millis(10) * i;
        let before = Instant::now();
        if due > before {
            thread::sleep(due - before);
            longest_sleep = longest_sleep.max(before.elapsed());
        }
        let block: Vec<i16> = (0..160).map(|i| n.wrapping_add(i)).collect();
        n = n.wrapping_add(160);
        assert!(feed.push(16_000, 1, &block), "block {i} not taken: {:?}", receiver.peers());
    }
    let pushed_in = started.elapsed();
    // Where the audio stopped, if it did: not taken from the feed (dropped),
    // not sent (the peers' mic_packets), or not received (the sender's stats)
    let state = || {
        format!(
            "{} samples of {} pushed in {pushed_in:?} (longest sleep {longest_sleep:?}), {} dropped by the feed; \
             sender {:?}; receiver {:?}; peers {:?}",
            got.lock().unwrap().samples.len(),
            BLOCKS * 160,
            feed.dropped(),
            asking.stats(),
            receiver.stats(),
            receiver.peers()
        )
    };
    let mut arriving = false;
    let enough = wait_for(LIMIT, || {
        arriving |= asking.stats().mic_arriving;
        got.lock().unwrap().samples.len() >= 8_000
    });
    assert!(enough, "{}", state());
    let stats = asking.stats();
    assert!(arriving && stats.mic_packets >= 100, "arriving {arriving}: {}", state());
    assert_eq!(stats.mic_lost, 0, "{}", state());
    {
        let g = got.lock().unwrap();
        assert_eq!(g.joined, [(16_000, 1)]);
        // In order and whole: one ramp (it may start late, never skips)
        let s = &g.samples;
        assert!(s.windows(2).all(|w| w[1] == w[0].wrapping_add(1)), "the ramp broke");
    }
    assert!(receiver.peers().iter().any(|p| p.wants_mic && p.mic_packets > 0), "{}", state());
    // The one that did not ask got none
    assert_eq!(quiet.stats().mic_packets, 0);
    assert!(quiet_got.lock().unwrap().joined.is_empty());
    // No longer asked: the microphone stops; the handler hears it left
    asking.set_want_mic(false);
    assert!(wait_for(LIMIT, || !feed.wanted()));
    assert!(!feed.push(16_000, 1, &[0; 160]), "nobody wants it");
    assert_eq!(got.lock().unwrap().left, 1);
    stop.store(true, Ordering::Relaxed);
    for f in feeders {
        f.join().unwrap();
    }
}

/// Forwards between a sender and a receiver until told to stop; records the
/// kind of every datagram the sender sends, in order
struct Proxy {
    addr: SocketAddr,
    forward: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    seen: Arc<Mutex<Vec<u8>>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Proxy {
    fn start(receiver: SocketAddr) -> Proxy {
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.set_read_timeout(Some(Duration::from_millis(20))).unwrap();
        let addr = socket.local_addr().unwrap();
        let forward = Arc::new(AtomicBool::new(true));
        let stop = Arc::new(AtomicBool::new(false));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let thread = {
            let (forward, stop, seen) = (forward.clone(), stop.clone(), seen.clone());
            thread::spawn(move || {
                let mut sender: Option<SocketAddr> = None;
                let mut buf = [0u8; 4096];
                while !stop.load(Ordering::Relaxed) {
                    let Ok((len, from)) = socket.recv_from(&mut buf) else { continue };
                    if from.port() == receiver.port() {
                        if let Some(s) = sender
                            && forward.load(Ordering::Relaxed)
                        {
                            let _ = socket.send_to(&buf[..len], s);
                        }
                    } else {
                        sender = Some(from);
                        if len > 5 {
                            seen.lock().unwrap().push(buf[5]);
                        }
                        if forward.load(Ordering::Relaxed) {
                            let _ = socket.send_to(&buf[..len], receiver);
                        }
                    }
                }
            })
        };
        Proxy { addr, forward, stop, seen, thread: Some(thread) }
    }

    /// How many datagrams the sender sent so far
    fn count(&self) -> usize {
        self.seen.lock().unwrap().len()
    }

    /// The kinds sent from the first handshake at or after number `n` on
    fn since_handshake(&self, n: usize) -> Vec<u8> {
        let init = lan_audio::wire::kind::SESSION_INIT;
        self.seen.lock().unwrap()[n..].iter().copied().skip_while(|&k| k != init).collect()
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// A receiver that stops answering gets nothing but a handshake a second;
/// a new address gets nothing sealed before a handshake there succeeds
#[test]
fn a_silent_or_new_address_gets_only_handshakes() {
    let config = ReceiverConfig { port: 0, me: receiving_pc(), pairings: Vec::new() };
    let receiver = Receiver::start(config, Box::new(Quiet)).unwrap();
    let me = sending_pc(7);
    let (pairing, _) = pair_with(&receiver, &me);
    let proxy = Proxy::start(local(&receiver));
    let config = SenderConfig { target: proxy.addr, me, pairing, want_mic: false };
    let (sender, sink) = Sender::start(config, None).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let feeder = feed_ramp(sink, stop.clone());
    assert!(wait_for(LIMIT, || sender.stats().answered), "{:?}", sender.stats());

    // The receiving PC goes silent (nothing comes back)
    proxy.forward.store(false, Ordering::Relaxed);
    assert!(wait_for(LIMIT, || !sender.stats().connected), "{:?}", sender.stats());
    // The sender gave the session up. What it sent before may still be on its
    // way to the proxy, but arrives ahead of the next handshake.
    let n = proxy.count();
    assert!(wait_for(LIMIT, || !proxy.since_handshake(n).is_empty()), "no handshake");
    let since = Instant::now();
    let dropped = sender.stats().dropped_frames;
    thread::sleep(Duration::from_secs(3));
    let kinds = proxy.since_handshake(n);
    let took = since.elapsed();
    assert!(kinds.iter().all(|&k| k == lan_audio::wire::kind::SESSION_INIT), "{kinds:x?}");
    // One a second in the time that really passed, the first one, and one
    // that was late to arrive
    assert!(kinds.len() as u64 <= took.as_secs() + 2, "{} datagrams in {took:?}", kinds.len());
    assert!(sender.stats().dropped_frames > dropped, "the audio meanwhile is dropped and counted");
    assert!(!sender.stats().connected);

    // It answers again: the stream comes back
    proxy.forward.store(true, Ordering::Relaxed);
    assert!(wait_for(LIMIT, || sender.stats().answered && sender.stats().connected));

    // Another address that never answers: only handshakes go there
    let silent = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    silent.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
    let since = Instant::now();
    sender.set_target(silent.local_addr().unwrap());
    let mut got = Vec::new();
    let mut buf = [0u8; 4096];
    while since.elapsed() < Duration::from_millis(2_500) || (got.is_empty() && since.elapsed() < LIMIT) {
        if let Ok((len, _)) = silent.recv_from(&mut buf)
            && len > 5
        {
            got.push(buf[5]);
        }
    }
    assert!(!got.is_empty(), "no handshake to the new address");
    assert!(got.iter().all(|&k| k == lan_audio::wire::kind::SESSION_INIT), "{got:x?}");
    let took = since.elapsed();
    assert!(got.len() as u64 <= took.as_secs() + 1, "{} datagrams in {took:?}", got.len());
    assert!(!sender.stats().connected);
    stop.store(true, Ordering::Relaxed);
    feeder.join().unwrap();
}

struct Ticks(Arc<std::sync::atomic::AtomicUsize>);

impl MicHandler for Ticks {
    fn joined(&mut self, _: u32, _: u16) {}
    fn audio(&mut self, _: u32, _: u16, _: &[i16]) {}
    fn left(&mut self) {}
    fn tick(&mut self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn the_microphone_handler_ticks_without_a_microphone() {
    let ticks = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let pairing = Pairing { peer_id: [0xA1; 16], name: String::new(), key: [1; 32] };
    let config =
        SenderConfig { target: SocketAddr::from(([127, 0, 0, 1], 9)), me: sending_pc(8), pairing, want_mic: true };
    let started = Instant::now();
    let (sender, _sink) = Sender::start(config, Some(Box::new(Ticks(ticks.clone())))).unwrap();
    assert!(wait_for(LIMIT, || ticks.load(Ordering::Relaxed) >= 5), "{} ticks", ticks.load(Ordering::Relaxed));
    // No more often than every 200 ms, the first at once
    let n = ticks.load(Ordering::Relaxed);
    let took = started.elapsed();
    assert!(n as u128 <= took.as_millis() / 200 + 1, "{n} ticks in {took:?}");
    drop(sender);
}
