//! The backend over a socket of the test's

use std::collections::VecDeque;

use bt_hci::HostSink;

use super::*;

#[derive(Default)]
struct State {
    /// What the next reads give
    incoming: VecDeque<io::Result<Vec<u8>>>,
    written: Vec<Vec<u8>>,
    /// What the next writes give, instead of taking all
    writes: VecDeque<io::Result<usize>>,
    /// HCI Reset is answered
    answers: bool,
    stopped: bool,
    /// In order: "write", "stop", "drop"
    log: Vec<&'static str>,
}

#[derive(Clone, Default)]
struct World(Arc<(Mutex<State>, Condvar)>);

impl World {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.0.lock().unwrap()
    }

    fn receives(&self, packet: io::Result<Vec<u8>>) {
        self.state().incoming.push_back(packet);
        self.0.1.notify_all();
    }
}

struct FakeSocket(World);

impl HciSocket for FakeSocket {
    fn write(&self, packet: &[u8]) -> io::Result<usize> {
        let mut s = self.0.state();
        s.log.push("write");
        s.written.push(packet.to_vec());
        if packet == RESET && s.answers {
            // Another command's answer first
            s.incoming.push_back(Ok(vec![4, 0x0E, 4, 1, 0x01, 0x10, 0]));
            s.incoming.push_back(Ok(vec![4, 0x0E, 4, 1, 0x03, 0x0C, 0]));
            self.0.0.1.notify_all();
        }
        s.writes.pop_front().unwrap_or(Ok(packet.len()))
    }

    fn read(&self, buffer: &mut [u8]) -> io::Result<Option<usize>> {
        let mut s = self.0.state();
        loop {
            if s.stopped {
                return Ok(None);
            }
            if let Some(next) = s.incoming.pop_front() {
                let packet = next?;
                buffer[..packet.len()].copy_from_slice(&packet);
                return Ok(Some(packet.len()));
            }
            s = self.0.0.1.wait(s).unwrap();
        }
    }

    fn stop(&self) {
        let mut s = self.0.state();
        s.stopped = true;
        s.log.push("stop");
        self.0.0.1.notify_all();
    }
}

impl Drop for FakeSocket {
    fn drop(&mut self) {
        self.0.state().log.push("drop");
    }
}

struct FakeOpener(World, Option<OpenFailure>);

impl Opener for FakeOpener {
    type Socket = FakeSocket;

    fn open(&mut self, controller: &str) -> Result<FakeSocket, OpenFailure> {
        assert_eq!(controller, "hci0");
        self.1.map_or_else(|| Ok(FakeSocket(self.0.clone())), Err)
    }
}

/// What the stack is told
#[derive(Default)]
struct Host(Mutex<Vec<(u8, Vec<u8>)>>, Mutex<Vec<String>>, Condvar);

impl HostSink for Host {
    fn current(&self) -> bool {
        true
    }
    fn deliver(&self, packet_type: u8, packet: &[u8]) {
        self.0.lock().unwrap().push((packet_type, packet.to_vec()));
    }
    fn packet_sent(&self) {
        panic!("a synchronous transport reports no packet sent");
    }
    fn fail(&self, why: &str) {
        self.1.lock().unwrap().push(why.into());
        self.2.notify_all();
    }
}

impl Host {
    fn failure(&self) -> String {
        let told = self.1.lock().unwrap();
        let (told, _) = self.2.wait_timeout_while(told, Duration::from_secs(10), |t| t.is_empty()).unwrap();
        told.first().cloned().expect("no failure told")
    }
}

fn open(world: &World) -> (HciSocketTransport<FakeOpener>, Arc<Host>) {
    let mut t = HciSocketTransport::with_opener("hci0", FakeOpener(world.clone(), None));
    let host = Arc::new(Host::default());
    t.open(Upstream::new(host.clone())).unwrap();
    (t, host)
}

#[test]
fn a_write_is_one_packet_with_its_type() {
    let world = World::default();
    let (mut t, _host) = open(&world);
    assert!(!t.is_async() && !t.is_h2());
    assert_eq!(t.max_acl_payload(), Some(1023));
    assert!(t.usb_descriptors().is_none());
    assert!(t.control(&bt_hci::ControlRequest::device_descriptor()).is_err());
    t.set_bootloader(true);
    assert!(t.send(1, &[0x01, 0x10, 0]));
    assert!(t.send(2, &[1, 0x20, 1, 0, 9]));
    assert_eq!(world.state().written, [vec![1, 0x01, 0x10, 0], vec![2, 1, 0x20, 1, 0, 9]]);
}

#[test]
fn packets_of_a_write_that_fails_are_told() {
    let world = World::default();
    let (mut t, host) = open(&world);
    let error = |kind: ErrorKind| Err(io::Error::from(kind));
    // A signal is no error; then a part, no room in time, a bad packet
    world.state().writes = [error(ErrorKind::Interrupted), Ok(4)].into();
    assert!(t.send(1, &[3, 12, 0]));
    assert_eq!(world.state().written.len(), 2);
    for refused in [Ok(3), error(ErrorKind::WouldBlock), error(ErrorKind::InvalidInput)] {
        world.state().writes = [refused].into();
        assert!(!t.send(1, &[3, 12, 0]));
    }
    // Not for the transport to decide that this is the end
    assert!(host.1.lock().unwrap().is_empty());
    world.state().writes = [error(ErrorKind::BrokenPipe)].into();
    assert!(!t.send(1, &[3, 12, 0]));
    assert_eq!(host.failure(), "the Bluetooth adapter is gone");
}

#[test]
fn whole_packets_are_handed_over_and_others_dropped() {
    let world = World::default();
    let (mut t, host) = open(&world);
    let packets: [&[u8]; 8] = [
        &[4, 0x13, 1, 0],
        // Cut off, too long, no type of a controller's, empty of a header
        &[4, 0x13, 2, 0],
        &[2, 1, 0x20, 1, 0, 9, 9],
        &[1, 3, 12, 0],
        &[9, 0],
        &[4],
        &[2, 1, 0x20, 1, 0, 9],
        &[5, 1, 0x20, 1, 0, 7],
    ];
    for p in packets {
        world.receives(Ok(p.to_vec()));
    }
    world.receives(Err(ErrorKind::Interrupted.into()));
    world.state().answers = true;
    // The close waits for the answer to its reset: everything is read then
    t.close();
    let got = host.0.lock().unwrap();
    assert_eq!(got[..3], [(4, vec![0x13, 1, 0]), (2, vec![1, 0x20, 1, 0, 9]), (5, vec![1, 0x20, 1, 0, 7])]);
    assert_eq!(got.len(), 5);
}

#[test]
fn an_adapter_that_goes_away_ends_the_stack() {
    for (last, why) in [
        (Err(ErrorKind::BrokenPipe.into()), "the Bluetooth adapter is gone"),
        (Ok(vec![]), "the system closed the Bluetooth adapter"),
        (Err(io::Error::other("odd")), "read error: odd"),
    ] {
        let world = World::default();
        let (mut t, host) = open(&world);
        world.receives(last);
        assert_eq!(host.failure(), why);
        // Nobody to reset
        let before = Instant::now();
        t.close();
        assert!(before.elapsed() < RESET_TIMEOUT || world.state().written.len() == 1);
    }
}

#[test]
fn a_close_resets_the_controller_first() {
    let world = World::default();
    world.state().answers = true;
    let (mut t, _host) = open(&world);
    let before = Instant::now();
    t.close();
    assert!(before.elapsed() < RESET_TIMEOUT, "it did not see the answer");
    assert_eq!(world.state().log, ["write", "stop", "drop"]);
    assert_eq!(world.state().written, [RESET]);
    t.close();
    assert!(!t.send(1, &[3, 12, 0]));
    assert_eq!(world.state().log.len(), 3, "closed once");
}

#[test]
fn a_close_does_not_wait_for_a_silent_controller_for_long() {
    let world = World::default();
    let (t, _host) = open(&world);
    let before = Instant::now();
    drop(t);
    assert!(before.elapsed() >= RESET_TIMEOUT && before.elapsed() < Duration::from_secs(10));
    assert_eq!(world.state().log, ["write", "stop", "drop"]);
    // One that takes nothing any more is not waited for
    let world = World::default();
    let (t, _host) = open(&world);
    world.state().writes = [Err(ErrorKind::WouldBlock.into())].into();
    drop(t);
    assert_eq!(world.state().log, ["write", "stop", "drop"]);
}

#[test]
fn an_open_that_is_refused_says_why() {
    let refusals = [Refusal::Permission, Refusal::Busy, Refusal::Missing, Refusal::Blocked, Refusal::Unsupported];
    let refusals = refusals.map(OpenFailure::Refused);
    for why in refusals.into_iter().chain([OpenFailure::HelperMissing, OpenFailure::HelperFailed]) {
        let mut t = HciSocketTransport::with_opener("hci0", FakeOpener(World::default(), Some(why)));
        let e = t.open(Upstream::new(Arc::new(Host::default()))).unwrap_err();
        assert_eq!(e, format!("hci0: {why}"));
        assert!(!t.send(1, &[3, 12, 0]));
        t.close();
    }
}
