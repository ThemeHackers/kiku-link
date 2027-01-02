//! Classic links of Windows', through a broker with a fake adapter: every
//! command the broker sends is answered here, event by event.

use super::super::on_air::OP_WRITE_SCAN_ENABLE;
use super::super::tests::{Rig, Sinks};
use super::super::{
    ACL, ANSWER_MAX, ASYNC_COMMANDS, HostDevices, LINK_COMMANDS, OP_READ_BUFFER_SIZE, OP_RESET, UNSPECIFIED, completed,
    failure,
};
use super::*;

const KEYBOARD: Address = [0x20, 0, 0, 0xD0, 0xA2, 0];
const MOUSE: Address = [0x21, 0, 0, 0xD0, 0xA2, 0];
const HEADSET: Address = [0x02, 0, 0, 0xD0, 0xA2, 0];
const GIAC: [u8; 3] = [0x33, 0x8B, 0x9E];

fn rig() -> Rig {
    Rig::new(&[])
}

fn page(addr: Address) -> Vec<u8> {
    let mut p = addr.to_vec();
    p.extend_from_slice(&[0x18, 0xCC, 2, 0, 0, 0, 1]);
    cmd(OP_CREATE_CONNECTION, &p)
}

/// As the broker sends it: no role switch while connecting
fn sent_page(addr: Address) -> Vec<u8> {
    let mut p = page(addr);
    *p.last_mut().unwrap() = 0;
    p
}

fn name_request(addr: Address) -> Vec<u8> {
    cmd(OP_REMOTE_NAME, &[&addr[..], &[2, 0, 0, 0]].concat())
}

fn inquiry(length: u8) -> Vec<u8> {
    cmd(OP_INQUIRY, &[&GIAC[..], &[length, 0]].concat())
}

fn connected(status: u8, handle: u8, addr: Address) -> Vec<u8> {
    [&[EVENT, 3, 11, status, handle, 0], &addr[..], &[1, 0]].concat()
}

/// A device connects by itself
fn request(addr: Address) -> Vec<u8> {
    [&[EVENT, 4, 10], &addr[..], &[0x40, 0x25, 0, 1]].concat()
}

fn answer(op: u16, addr: Address, last: u8) -> Vec<u8> {
    cmd(op, &[&addr[..], &[last]].concat())
}

fn link_key(addr: Address) -> Vec<u8> {
    [&[EVENT, 0x18, 23], &addr[..], &[0x55; 16], &[4]].concat()
}

fn disconnected(handle: u8, reason: u8) -> Vec<u8> {
    vec![EVENT, 5, 4, 0, handle, 0, reason]
}

const INQUIRY_COMPLETE: [u8; 4] = [EVENT, 1, 1, 0];

fn extended_result(addr: Address) -> Vec<u8> {
    let mut p = [&[EVENT, 0x2F, 255, 1], &addr[..], &[1, 0, 0x40, 0x25, 0, 0x34, 0x12, 0xC9]].concat();
    p.resize(258, 0xEE);
    p
}

impl Sinks {
    fn clear(&mut self) {
        *self = Sinks::default();
    }
}

impl Broker {
    /// The adapter takes every command that waits
    fn pump_all(&mut self, io: &mut Sinks) {
        while let Some((_, op)) = self.inflight {
            let known = [OP_ACCEPT_CONNECTION, OP_REJECT_CONNECTION, OP_DISCONNECT, OP_CREATE_CONNECTION];
            self.on_packet(io, &if known.contains(&op) { status_event(op, 0) } else { complete(op, 0) });
        }
    }
}

impl Rig {
    /// Windows can be connected to, and found
    fn windows_scans(&mut self, scans: u8) {
        self.guest(&cmd(OP_WRITE_SCAN_ENABLE, &[scans]));
        self.io.clear();
    }

    /// This host runs, and can be connected to
    fn set_up(&mut self) {
        self.primary(&cmd(OP_WRITE_SCAN_ENABLE, &[2]));
        self.accept_complete();
        self.io.clear();
    }

    /// The adapter carries out what it got last
    fn accept_complete(&mut self) {
        let op = u16_at(self.io.phy.last().unwrap(), 1);
        self.controller(&complete(op, 0));
    }

    /// The adapter takes the command in flight, `op`
    fn accept_answer_to(&mut self, op: u16) {
        self.controller(&if op == OP_WRITE_SCAN_ENABLE { complete(op, 0) } else { status_event(op, 0) });
    }

    fn accept_answer(&mut self) {
        let op = self.b.inflight.as_ref().unwrap().1;
        self.accept_answer_to(op);
    }

    fn step(&mut self) {
        self.b.classic_step(&mut self.io);
    }

    /// The adapter accepts the command it got last
    fn accept(&mut self) {
        let op = u16_at(self.io.phy.last().unwrap(), 1);
        self.controller(&status_event(op, 0));
    }

    /// Windows' link to `addr`
    fn windows_link(&mut self, handle: u8, addr: Address) {
        self.guest(&page(addr));
        assert_eq!(self.io.phy.last(), Some(&sent_page(addr)));
        self.accept();
        self.controller(&connected(0, handle, addr));
        assert_eq!(self.io.guest.last(), Some(&connected(0, handle, addr)));
        self.io.clear();
    }

    /// This host's link to `addr`, its setup window over
    fn host_link(&mut self, handle: u8, addr: Address) {
        self.primary(&page(addr));
        self.accept();
        self.controller(&connected(0, handle, addr));
        assert_eq!(self.io.primary.last(), Some(&connected(0, handle, addr)));
        self.advance(SETUP.as_millis() as u64);
        self.io.clear();
    }

    /// This host streams on `handle` for `ms`, a packet each 20 ms
    fn stream(&mut self, handle: u8, ms: u64) {
        let mut packet = vec![ACL, handle, 0x20, 0x58, 0x02];
        packet.resize(5 + 600, 0);
        for _ in 0..ms / 20 {
            self.primary(&packet);
            self.advance(20);
        }
        self.io.phy.clear();
    }

    fn adapter_got(&mut self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.io.phy)
    }
}

#[test]
fn windows_connects_pairs_encrypts_and_disconnects() {
    let mut r = rig();
    assert!(r.guest(&page(KEYBOARD)));
    assert_eq!(r.told(), [status_event(OP_CREATE_CONNECTION, 0)]);
    assert_eq!(r.adapter_got(), [sent_page(KEYBOARD)]);
    r.controller(&status_event(OP_CREATE_CONNECTION, 0));
    // The adapter's Command Status is not passed on: Windows has one
    assert!(r.told().is_empty());
    r.controller(&connected(0, 7, KEYBOARD));
    assert_eq!(r.told(), [connected(0, 7, KEYBOARD)]);
    assert_eq!(r.io.changes, [true]);
    // By handle, both ways
    for (op, event) in [
        (0x041Bu16, vec![EVENT, 0x0B, 11, 0, 7, 0, 1, 2, 3, 4, 5, 6, 7, 8]),
        (0x041C, vec![EVENT, 0x23, 13, 0, 7, 0, 1, 1, 1, 2, 3, 4, 5, 6, 7, 8]),
        (0x041D, vec![EVENT, 0x0C, 8, 0, 7, 0, 9, 1, 2, 3, 4]),
        (0x041F, vec![EVENT, 0x1C, 5, 0, 7, 0, 1, 2]),
        (0x040F, vec![EVENT, 0x1D, 5, 0, 7, 0, 0x18, 0xCC]),
        (0x0803, vec![EVENT, 0x14, 6, 0, 7, 0, 2, 10, 0]),
        (0x0411, vec![EVENT, 0x06, 3, 0, 7, 0]),
        (0x0413, vec![EVENT, 0x08, 4, 0, 7, 0, 1]),
    ] {
        let command = cmd(op, &[7, 0, 1]);
        assert!(r.guest(&command));
        assert_eq!(r.adapter_got(), [command], "{op:04x}");
        r.controller(&status_event(op, 0));
        r.controller(&event);
        assert_eq!(r.told(), [status_event(op, 0), event], "{op:04x}");
    }
    // By address: the pairing
    let with_address = |code: u8, rest: &[u8]| {
        let mut p = vec![EVENT, code, (6 + rest.len()) as u8];
        p.extend_from_slice(&KEYBOARD);
        p.extend_from_slice(rest);
        p
    };
    for (event, reply) in [
        (with_address(0x17, &[]), 0x040Cu16),
        (with_address(0x31, &[]), 0x042B),
        (with_address(0x32, &[3, 0, 0]), 0),
        (with_address(0x33, &[1, 2, 3, 0]), 0x042C),
        (with_address(0x34, &[]), 0x042E),
        (with_address(0x35, &[]), 0x0433),
        (with_address(0x3B, &[1, 2, 3, 0]), 0),
        (with_address(0x16, &[]), 0x040D),
    ] {
        r.controller(&event);
        assert_eq!(r.told(), [event]);
        if reply != 0 {
            let command = cmd(reply, &KEYBOARD);
            assert!(r.guest(&command));
            assert_eq!(r.adapter_got(), [command]);
            let answer = address_answer(reply, 0, KEYBOARD);
            r.controller(&answer);
            assert_eq!(r.told(), [answer]);
        }
    }
    let paired = [&[EVENT, 0x36, 7, 0], &KEYBOARD[..]].concat();
    let role = [&[EVENT, 0x12, 8, 0], &KEYBOARD[..], &[1]].concat();
    r.controller(&paired);
    r.controller(&role);
    assert_eq!(r.told(), [paired, role]);
    r.guest(&cmd(OP_DISCONNECT, &[7, 0, 0x13]));
    r.accept();
    r.told();
    r.controller(&disconnected(7, 0x16));
    assert_eq!(r.told(), [disconnected(7, 0x16)]);
    assert_eq!(r.io.changes, [true, false]);
    assert!(r.io.primary.is_empty());
    // Its handle is nobody's again
    r.guest(&cmd(0x0411, &[7, 0]));
    assert_eq!(r.told(), [status_event(0x0411, UNKNOWN_CONNECTION)]);
}

/// Every command with a handle or an address: only for a device of
/// Windows', and never from this host for one
#[test]
fn commands_only_on_own_links() {
    let mut r = rig();
    r.windows_link(7, KEYBOARD);
    r.host_link(8, HEADSET);
    for op in LINK_COMMANDS {
        r.guest(&cmd(op, &[8, 0, 1]));
        r.primary(&cmd(op, &[7, 0, 1]));
        assert_eq!(r.told(), [failure(op, 2, &[8, 0])], "{op:04x}");
        assert_eq!(std::mem::take(&mut r.io.primary), [failure(op, 2, &[7, 0])], "{op:04x}");
    }
    for op in ADDRESS_COMMANDS {
        r.guest(&cmd(op, &HEADSET));
        r.primary(&cmd(op, &KEYBOARD));
        assert_eq!(r.told(), [address_answer(op, 2, HEADSET)], "{op:04x}");
        assert_eq!(std::mem::take(&mut r.io.primary), [address_answer(op, 2, KEYBOARD)], "{op:04x}");
    }
    assert!(r.adapter_got().is_empty());
}

/// Windows sets it on its classic links without asking whether the
/// controller has the command (#983). Each link has its own in the adapter:
/// this host's audio keeps the one it has
#[test]
fn windows_sets_the_flush_timeout_of_its_own_links_only() {
    const READ: u16 = 0x0C27;
    const WRITE: u16 = 0x0C28;
    let mut r = rig();
    r.windows_link(7, KEYBOARD);
    r.host_link(8, HEADSET);
    let write = |handle| cmd(WRITE, &[handle, 0, 0xA0, 0]);
    // This host's link, and none at all
    for handle in [8, 9] {
        r.guest(&write(handle));
        r.guest(&cmd(READ, &[handle, 0]));
        assert_eq!(r.told(), [complete_with(WRITE, &[2, handle, 0]), complete_with(READ, &[2, handle, 0, 0, 0])]);
    }
    assert!(r.adapter_got().is_empty());
    for (command, answer) in
        [(write(7), complete_with(WRITE, &[0, 7, 0])), (cmd(READ, &[7, 0]), complete_with(READ, &[0, 7, 0, 0xA0, 0]))]
    {
        r.guest(&command);
        assert_eq!(r.adapter_got(), [command]);
        r.controller(&answer);
        assert_eq!(r.told(), [answer]);
    }
    // What the adapter then flushes, the owner of the link hears of
    for handle in [7, 8] {
        r.controller(&[EVENT, 0x11, 2, handle, 0]);
    }
    assert_eq!(r.told(), [[EVENT, 0x11, 2, 7, 0]]);
    assert_eq!(r.io.primary, [[EVENT, 0x11, 2, 8, 0]]);
}

/// Windows drops an answer without success that lacks the handle or the
/// address, and logs an error (BTHUSB event 5)
#[test]
fn failures_tell_what_they_are_about() {
    for op in LINK_COMMANDS.into_iter().filter(|op| !ASYNC_COMMANDS.contains(op)) {
        let answer = failure(op, 1, &[7, 1, 9]);
        assert_eq!(answer[6..9], [1, 7, 1], "{op:04x}");
        assert!(answer[9..].iter().all(|&b| b == 0), "{op:04x}");
        // The adapter's own, cut short: Windows gets the whole one
        let mut r = rig();
        r.windows_link(7, KEYBOARD);
        r.guest(&cmd(op, &[7, 0, 9]));
        r.controller(&complete(op, 1));
        assert_eq!(r.told(), [failure(op, 1, &[7, 0])], "{op:04x}");
    }
    // ...and none at all
    let mut r = rig();
    r.windows_link(7, KEYBOARD);
    r.guest(&answer(0x040C, KEYBOARD, 0));
    r.advance(ANSWER_MAX.as_millis() as u64);
    r.b.tick(&mut r.io);
    assert_eq!(r.told(), [address_answer(0x040C, UNSPECIFIED, KEYBOARD)]);
}

#[test]
fn pairing_events_of_this_hosts_devices_stay_here() {
    let mut r = rig();
    r.windows_link(7, KEYBOARD);
    r.host_link(8, HEADSET);
    let events = [
        [&[EVENT, 0x17, 6], &HEADSET[..]].concat(),
        [&[EVENT, 0x12, 8, 0], &HEADSET[..], &[1]].concat(),
        vec![EVENT, 0x08, 4, 0, 8, 0, 1],
        vec![EVENT, 0x14, 6, 0, 8, 0, 2, 10, 0],
        [&[EVENT, 0x04, 10], &MOUSE[..], &[0, 0, 0, 1]].concat(),
    ];
    for e in &events {
        r.controller(e);
    }
    assert_eq!(r.io.primary, events);
    assert!(r.told().is_empty());
}

#[test]
fn blue_casters_devices_are_refused() {
    let mut r = rig();
    // Connected
    r.host_link(8, HEADSET);
    r.guest(&page(HEADSET));
    assert_eq!(r.told(), [status_event(OP_CREATE_CONNECTION, NOT_YOURS)]);
    // Saved as an audio device
    r.b.set_host_devices(&HostDevices { audio: vec!["00:A2:D0:00:00:21".into()], paired: Vec::new() });
    r.guest(&page(MOUSE));
    assert_eq!(r.told(), [status_event(OP_CREATE_CONNECTION, NOT_YOURS)]);
    // Being connected to
    r.primary(&page(KEYBOARD));
    r.adapter_got();
    r.guest(&page(KEYBOARD));
    assert_eq!(r.told(), [status_event(OP_CREATE_CONNECTION, NOT_YOURS)]);
    assert!(r.adapter_got().is_empty());
    // The headset's link is as it was
    assert_eq!(r.b.classic.owner(8), Some(Owner::BlueCaster));
}

#[test]
fn other_refusals() {
    let mut r = rig();
    r.guest(&cmd(OP_CREATE_CONNECTION, &KEYBOARD));
    assert_eq!(r.told(), [status_event(OP_CREATE_CONNECTION, INVALID_PARAMETERS)]);
    r.b.audio_ready = false;
    r.guest(&page(KEYBOARD));
    assert_eq!(r.told(), [status_event(OP_CREATE_CONNECTION, DISALLOWED)]);
    r.b.audio_ready = true;
    for n in 0..MAX_LINKS as u8 {
        r.windows_link(1 + n, [n, 1, 1, 1, 1, 1]);
    }
    r.guest(&page([0, 1, 1, 1, 1, 1]));
    assert_eq!(r.told(), [status_event(OP_CREATE_CONNECTION, ALREADY_EXISTS)]);
    r.guest(&page(KEYBOARD));
    assert_eq!(r.told(), [status_event(OP_CREATE_CONNECTION, LIMIT_EXCEEDED)]);
    // An adapter with one buffer has none for Windows
    let mut r = rig();
    r.b.credits.adapter(1021, 1);
    r.guest(&page(KEYBOARD));
    assert_eq!(r.told(), [status_event(OP_CREATE_CONNECTION, LIMITED_RESOURCES)]);
    assert!(r.adapter_got().is_empty());
}

#[test]
fn pages_go_one_at_a_time() {
    let mut r = rig();
    r.guest(&page(KEYBOARD));
    r.guest(&page(MOUSE));
    assert_eq!(r.told(), vec![status_event(OP_CREATE_CONNECTION, 0); 2]);
    assert_eq!(r.adapter_got(), [sent_page(KEYBOARD)]);
    assert_eq!(r.io.decisions, ["windows operation waits"]);
    r.controller(&status_event(OP_CREATE_CONNECTION, 0));
    r.controller(&connected(PAGE_TIMEOUT, 0, KEYBOARD));
    assert_eq!(r.told(), [connected(PAGE_TIMEOUT, 0, KEYBOARD)]);
    assert_eq!(r.adapter_got(), [sent_page(MOUSE)]);
}

/// This host's page timeout is 20 s, and the adapter has only one
#[test]
fn a_page_of_windows_ends_after_the_usual_page_timeout() {
    let mut r = rig();
    r.guest(&page(KEYBOARD));
    r.accept();
    r.told();
    r.adapter_got();
    r.advance(5000);
    r.step();
    assert!(r.adapter_got().is_empty());
    r.advance(200);
    r.step();
    assert_eq!(r.adapter_got(), [cmd(OP_CREATE_CANCEL, &KEYBOARD)]);
    r.controller(&address_answer(OP_CREATE_CANCEL, 0, KEYBOARD));
    r.controller(&connected(UNKNOWN_CONNECTION, 0, KEYBOARD));
    assert_eq!(r.told(), [connected(PAGE_TIMEOUT, 0, KEYBOARD)]);
}

#[test]
fn windows_cancels_a_page() {
    let mut r = rig();
    r.guest(&page(KEYBOARD));
    r.guest(&page(MOUSE));
    r.accept();
    r.told();
    r.adapter_got();
    // One that has not started
    r.guest(&cmd(OP_CREATE_CANCEL, &MOUSE));
    assert_eq!(r.told(), [address_answer(OP_CREATE_CANCEL, 0, MOUSE), connected(UNKNOWN_CONNECTION, 0, MOUSE)]);
    assert!(r.adapter_got().is_empty());
    // The one at the adapter
    r.guest(&cmd(OP_CREATE_CANCEL, &KEYBOARD));
    assert_eq!(r.told(), [address_answer(OP_CREATE_CANCEL, 0, KEYBOARD)]);
    assert_eq!(r.adapter_got(), [cmd(OP_CREATE_CANCEL, &KEYBOARD)]);
    r.controller(&address_answer(OP_CREATE_CANCEL, 0, KEYBOARD));
    r.controller(&connected(UNKNOWN_CONNECTION, 0, KEYBOARD));
    assert_eq!(r.told(), [connected(UNKNOWN_CONNECTION, 0, KEYBOARD)]);
    // None
    r.guest(&cmd(OP_CREATE_CANCEL, &KEYBOARD));
    assert_eq!(r.told(), [address_answer(OP_CREATE_CANCEL, UNKNOWN_CONNECTION, KEYBOARD)]);
}

#[test]
fn a_connection_that_beats_its_cancel_is_windows() {
    let mut r = rig();
    r.guest(&page(KEYBOARD));
    r.accept();
    r.guest(&cmd(OP_CREATE_CANCEL, &KEYBOARD));
    r.told();
    r.controller(&connected(0, 7, KEYBOARD));
    r.controller(&address_answer(OP_CREATE_CANCEL, ALREADY_EXISTS, KEYBOARD));
    assert_eq!(r.told(), [connected(0, 7, KEYBOARD)]);
    assert_eq!(r.b.classic.owner(7), Some(Owner::Windows));
}

#[test]
fn a_page_gives_way_to_this_hosts() {
    let mut r = rig();
    r.guest(&page(KEYBOARD));
    r.accept();
    r.told();
    r.adapter_got();
    r.primary(&page(HEADSET));
    // This host's waits for the end of Windows'
    assert_eq!(r.adapter_got(), [cmd(OP_CREATE_CANCEL, &KEYBOARD)]);
    r.controller(&address_answer(OP_CREATE_CANCEL, 0, KEYBOARD));
    assert!(r.adapter_got().is_empty());
    r.controller(&connected(UNKNOWN_CONNECTION, 0, KEYBOARD));
    assert_eq!(r.adapter_got(), [page(HEADSET)]);
    r.controller(&status_event(OP_CREATE_CONNECTION, 0));
    assert_eq!(r.io.primary, [status_event(OP_CREATE_CONNECTION, 0)]);
    // Windows' starts again when this host's ended
    r.advance(1000);
    r.step();
    assert!(r.adapter_got().is_empty());
    r.controller(&connected(PAGE_TIMEOUT, 0, HEADSET));
    assert_eq!(r.adapter_got(), [sent_page(KEYBOARD)]);
    // Windows heard nothing of all this
    assert!(r.told().is_empty());
    // The second time it keeps the radio for a while
    r.controller(&status_event(OP_CREATE_CONNECTION, 0));
    r.primary(&page(HEADSET));
    assert!(r.adapter_got().is_empty());
    r.advance(SLICE.as_millis() as u64);
    r.step();
    assert_eq!(r.adapter_got(), [cmd(OP_CREATE_CANCEL, &KEYBOARD)]);
}

/// Whatever the adapter does, this host's page is not held longer than this
#[test]
fn this_hosts_page_waits_a_bounded_time() {
    let mut r = rig();
    r.guest(&page(KEYBOARD));
    r.accept();
    r.primary(&page(HEADSET));
    r.controller(&address_answer(OP_CREATE_CANCEL, 0, KEYBOARD));
    r.adapter_got();
    r.advance(HOLD_MAX.as_millis() as u64);
    r.step();
    assert_eq!(r.adapter_got(), [page(HEADSET)]);
}

#[test]
fn a_device_this_host_pages_is_taken_from_windows() {
    let mut r = rig();
    r.windows_link(7, HEADSET);
    r.primary(&page(HEADSET));
    assert_eq!(r.adapter_got(), [cmd(OP_DISCONNECT, &[7, 0, 0x13])]);
    r.controller(&status_event(OP_DISCONNECT, 0));
    assert!(r.adapter_got().is_empty());
    r.controller(&disconnected(7, 0x16));
    assert_eq!(r.told(), [disconnected(7, 0x16)]);
    assert_eq!(r.adapter_got(), [page(HEADSET)]);
}

#[test]
fn nothing_starts_while_this_host_connects_or_starts_its_stream() {
    let mut r = rig();
    r.primary(&page(HEADSET));
    r.accept();
    r.adapter_got();
    r.guest(&page(KEYBOARD));
    assert_eq!(r.told(), [status_event(OP_CREATE_CONNECTION, 0)]);
    r.controller(&connected(0, 8, HEADSET));
    r.advance(1000);
    r.step();
    assert!(r.adapter_got().is_empty());
    // The stream runs: the page starts long before the window's end
    r.stream(8, 1100);
    r.step();
    assert_eq!(r.adapter_got(), [sent_page(KEYBOARD)]);
    r.controller(&status_event(OP_CREATE_CONNECTION, 0));
    r.controller(&connected(0, 7, KEYBOARD));
    // It stops: maybe to start again at once
    r.advance(300);
    r.guest(&page(MOUSE));
    r.step();
    assert!(r.adapter_got().is_empty());
    r.advance(RESTART.as_millis() as u64);
    r.step();
    assert_eq!(r.adapter_got(), [sent_page(MOUSE)]);
}

/// ...which ends even when no stream comes
#[test]
fn the_setup_window_is_bounded() {
    let mut r = rig();
    r.primary(&page(HEADSET));
    r.accept();
    r.controller(&connected(0, 8, HEADSET));
    r.adapter_got();
    r.guest(&page(KEYBOARD));
    r.advance(SETUP.as_millis() as u64);
    r.step();
    assert_eq!(r.adapter_got(), [sent_page(KEYBOARD)]);
}

#[test]
fn what_cannot_start_in_time_fails() {
    let mut r = rig();
    r.primary(&page(HEADSET));
    r.accept();
    r.guest(&page(KEYBOARD));
    r.guest(&name_request(MOUSE));
    r.guest(&inquiry(8));
    r.told();
    r.adapter_got();
    r.advance(WAIT_MAX.as_millis() as u64);
    r.step();
    let told = r.told();
    assert_eq!(told[0], connected(PAGE_TIMEOUT, 0, KEYBOARD));
    assert_eq!((&told[1][..4], &told[1][4..10]), (&[EVENT, 7, 255, PAGE_TIMEOUT][..], &MOUSE[..]));
    assert_eq!(told[1].len(), 258);
    assert_eq!(told[2], INQUIRY_COMPLETE);
    assert!(r.adapter_got().is_empty());
}

#[test]
fn a_busy_adapter_is_asked_again() {
    let mut r = rig();
    r.guest(&page(KEYBOARD));
    r.told();
    r.controller(&status_event(OP_CREATE_CONNECTION, CONTROLLER_BUSY));
    assert!(r.told().is_empty());
    r.adapter_got();
    r.advance(RETRY.as_millis() as u64);
    r.step();
    assert_eq!(r.adapter_got(), [sent_page(KEYBOARD)]);
    // Another refusal is final
    r.controller(&status_event(OP_CREATE_CONNECTION, ALREADY_EXISTS));
    assert_eq!(r.told(), [connected(ALREADY_EXISTS, 0, KEYBOARD)]);
}

#[test]
fn name_requests_go_back_to_who_asked() {
    let mut r = rig();
    let named = |addr: Address| {
        let mut p = [&[EVENT, 7, 255, 0], &addr[..], b"a name"].concat();
        p.resize(258, 0);
        p
    };
    r.guest(&name_request(KEYBOARD));
    assert_eq!(r.told(), [status_event(OP_REMOTE_NAME, 0)]);
    r.accept();
    // This host's waits for it
    r.adapter_got();
    r.primary(&name_request(HEADSET));
    assert!(r.adapter_got().is_empty());
    let features = [&[EVENT, 0x3D, 14], &KEYBOARD[..], &[1; 8]].concat();
    r.controller(&features);
    r.controller(&named(KEYBOARD));
    assert_eq!(r.told(), [features, named(KEYBOARD)]);
    assert_eq!(r.adapter_got(), [name_request(HEADSET)]);
    r.accept_host_name();
    r.controller(&named(HEADSET));
    assert_eq!(r.io.primary.last(), Some(&named(HEADSET)));
    // Cancelled
    r.guest(&name_request(KEYBOARD));
    r.accept();
    r.told();
    r.guest(&cmd(OP_REMOTE_NAME_CANCEL, &KEYBOARD));
    assert_eq!(r.told(), [address_answer(OP_REMOTE_NAME_CANCEL, 0, KEYBOARD)]);
    r.controller(&address_answer(OP_REMOTE_NAME_CANCEL, 0, KEYBOARD));
    let mut gone = named(KEYBOARD);
    gone[3] = UNKNOWN_CONNECTION;
    r.controller(&gone);
    assert_eq!(r.told()[0][..4], [EVENT, 7, 255, UNKNOWN_CONNECTION]);
}

impl Rig {
    fn accept_host_name(&mut self) {
        self.controller(&status_event(OP_REMOTE_NAME, 0));
    }
}

#[test]
fn an_inquiry_of_windows() {
    let mut r = rig();
    // The adapter answers in the format Windows asked for, then again in
    // this host's
    r.primary(&cmd(OP_WRITE_INQUIRY_MODE, &[2]));
    r.controller(&complete(OP_WRITE_INQUIRY_MODE, 0));
    assert!(!r.guest(&cmd(OP_WRITE_INQUIRY_MODE, &[1])));
    r.adapter_got();
    r.guest(&inquiry(10));
    assert_eq!(r.told(), [status_event(OP_INQUIRY, 0)]);
    assert_eq!(r.adapter_got(), [cmd(OP_WRITE_INQUIRY_MODE, &[1])]);
    r.controller(&complete(OP_WRITE_INQUIRY_MODE, 0));
    assert_eq!(r.adapter_got(), [inquiry(10)]);
    r.controller(&status_event(OP_INQUIRY, 0));
    r.guest(&inquiry(10));
    assert_eq!(r.told(), [status_event(OP_INQUIRY, DISALLOWED)]);
    r.io.primary.clear();
    let result = [&[EVENT, 0x22, 15, 1], &KEYBOARD[..], &[1, 0, 0x40, 0x25, 0, 0x34, 0x12, 0xC9]].concat();
    r.controller(&result);
    r.controller(&INQUIRY_COMPLETE);
    assert_eq!(r.told(), [result, INQUIRY_COMPLETE.to_vec()]);
    assert!(r.io.primary.is_empty());
    r.primary(&inquiry(8));
    assert_eq!(r.adapter_got(), [cmd(OP_WRITE_INQUIRY_MODE, &[2])]);
    r.controller(&complete(OP_WRITE_INQUIRY_MODE, 0));
    assert_eq!(r.adapter_got(), [inquiry(8)]);
}

#[test]
fn an_inquiry_beside_this_hosts_gets_its_results() {
    let mut r = rig();
    r.primary(&cmd(OP_WRITE_INQUIRY_MODE, &[2]));
    r.controller(&complete(OP_WRITE_INQUIRY_MODE, 0));
    r.primary(&inquiry(8));
    r.accept();
    r.adapter_got();
    r.io.primary.clear();
    r.guest(&inquiry(8));
    r.told();
    assert!(r.adapter_got().is_empty());
    let result = extended_result(KEYBOARD);
    r.controller(&result);
    r.controller(&INQUIRY_COMPLETE);
    // Windows' mode is the standard one
    let standard = [&[EVENT, 0x02, 15, 1], &KEYBOARD[..], &[1, 0, 0, 0x40, 0x25, 0, 0x34, 0x12]].concat();
    assert_eq!(r.told(), [standard, INQUIRY_COMPLETE.to_vec()]);
    assert_eq!(r.io.primary, [result, INQUIRY_COMPLETE.to_vec()]);
}

#[test]
fn results_in_the_format_asked_for() {
    let extended = extended_result(KEYBOARD);
    assert_eq!(result_for(2, &extended), extended);
    let rssi = [&[EVENT, 0x22, 15, 1], &KEYBOARD[..], &[1, 0, 0x40, 0x25, 0, 0x34, 0x12, 0xC9]].concat();
    assert_eq!(result_for(1, &extended), rssi);
    assert_eq!(result_for(1, &rssi), rssi);
    let standard = [&[EVENT, 0x02, 15, 1], &KEYBOARD[..], &[1, 0, 0, 0x40, 0x25, 0, 0x34, 0x12]].concat();
    assert_eq!(result_for(0, &rssi), standard);
    assert_eq!(result_for(0, &standard), standard);
}

#[test]
fn this_hosts_inquiry_takes_over_windows() {
    let mut r = rig();
    r.guest(&inquiry(10));
    r.accept();
    r.told();
    r.adapter_got();
    r.primary(&inquiry(8));
    assert_eq!(r.adapter_got(), [cmd(OP_INQUIRY_CANCEL, &[])]);
    // Windows' ends by itself just before
    r.controller(&INQUIRY_COMPLETE);
    r.controller(&complete(OP_INQUIRY_CANCEL, DISALLOWED));
    assert!(r.io.primary.is_empty());
    assert!(r.told().is_empty());
    assert_eq!(r.adapter_got(), [inquiry(8)]);
    r.controller(&status_event(OP_INQUIRY, 0));
    r.controller(&INQUIRY_COMPLETE);
    assert_eq!(r.told(), [INQUIRY_COMPLETE]);
    assert_eq!(r.io.primary, [status_event(OP_INQUIRY, 0), INQUIRY_COMPLETE.to_vec()]);
}

#[test]
fn an_inquiry_ends_for_a_page_and_when_cancelled() {
    // This host's page
    let mut r = rig();
    r.guest(&inquiry(10));
    r.accept();
    r.told();
    r.adapter_got();
    r.primary(&page(HEADSET));
    assert_eq!(r.told(), [INQUIRY_COMPLETE]);
    assert_eq!(r.adapter_got(), [cmd(OP_INQUIRY_CANCEL, &[])]);
    r.controller(&complete(OP_INQUIRY_CANCEL, 0));
    assert_eq!(r.adapter_got(), [page(HEADSET)]);
    // Windows' own
    let mut r = rig();
    r.guest(&inquiry(10));
    r.accept();
    r.told();
    r.guest(&page(KEYBOARD));
    assert_eq!(r.told(), [status_event(OP_CREATE_CONNECTION, 0), INQUIRY_COMPLETE.to_vec()]);
    r.controller(&complete(OP_INQUIRY_CANCEL, 0));
    assert_eq!(r.io.phy.last(), Some(&sent_page(KEYBOARD)));
    // Inquiry Cancel: no Inquiry Complete then
    let mut r = rig();
    r.guest(&inquiry(10));
    r.accept();
    r.told();
    r.guest(&cmd(OP_INQUIRY_CANCEL, &[]));
    r.guest(&cmd(OP_INQUIRY_CANCEL, &[]));
    assert_eq!(r.told(), [complete(OP_INQUIRY_CANCEL, 0), complete(OP_INQUIRY_CANCEL, DISALLOWED)]);
    assert_eq!(r.io.phy.last(), Some(&cmd(OP_INQUIRY_CANCEL, &[])));
}

#[test]
fn an_inquiry_beside_audio_is_short_and_spaced() {
    let mut r = rig();
    r.host_link(8, HEADSET);
    r.stream(8, 1100);
    r.guest(&inquiry(10));
    assert_eq!(r.adapter_got(), [inquiry(INQUIRY_BESIDE_AUDIO)]);
    r.controller(&status_event(OP_INQUIRY, 0));
    r.controller(&INQUIRY_COMPLETE);
    r.told();
    // The next one waits, and ends with nothing found
    r.guest(&inquiry(10));
    r.stream(8, WAIT_MAX.as_millis() as u64);
    assert_eq!(r.told(), [status_event(OP_INQUIRY, 0)]);
    r.step();
    assert_eq!(r.told(), [INQUIRY_COMPLETE]);
    r.stream(8, WAIT_MAX.as_millis() as u64);
    r.guest(&inquiry(10));
    assert_eq!(r.adapter_got(), [inquiry(INQUIRY_BESIDE_AUDIO)]);
}

/// The #983 guarantee, also from an adapter that forgets the end
#[test]
fn an_inquiry_always_ends() {
    let mut r = rig();
    r.guest(&inquiry(8));
    r.accept();
    r.told();
    r.advance((units(8) + OVERDUE).as_millis() as u64);
    r.step();
    assert_eq!(r.told(), [INQUIRY_COMPLETE]);
    // While this host starts, the virtual controller answers
    r.b.audio_ready = false;
    assert!(!r.guest(&inquiry(8)));
    r.guest(&cmd(OP_INQUIRY, &[1]));
    assert_eq!(r.told(), [status_event(OP_INQUIRY, INVALID_PARAMETERS)]);
}

#[test]
fn windows_data_keeps_to_its_share() {
    let mut r = rig();
    r.primary(&cmd(OP_READ_BUFFER_SIZE, &[]));
    r.controller(&complete_with(OP_READ_BUFFER_SIZE, &[0, 0xFD, 3, 64, 8, 0, 2, 0]));
    assert_eq!(r.io.primary.last(), Some(&complete_with(OP_READ_BUFFER_SIZE, &[0, 0xFD, 3, 64, 6, 0, 2, 0])));
    assert!(r.guest(&cmd(OP_READ_BUFFER_SIZE, &[])));
    assert_eq!(r.told(), [complete_with(OP_READ_BUFFER_SIZE, &[0, 0xFD, 3, 0, 4, 0, 0, 0])]);
    r.windows_link(7, KEYBOARD);
    r.host_link(8, HEADSET);
    let data = |n: u8| vec![ACL, 7, 0x20, 1, 0, n];
    for n in 0..4 {
        r.guest(&data(n));
    }
    assert_eq!(r.adapter_got(), [data(0), data(1)]);
    // This host's packets go at once
    let audio = [ACL, 8, 0x20, 1, 0, 9];
    assert!(r.primary(&audio));
    assert_eq!(r.adapter_got(), [audio]);
    r.controller(&completed(&[(8, 1), (7, 1)]));
    assert_eq!(r.told(), [completed(&[(7, 1)])]);
    assert_eq!(r.io.primary, [completed(&[(8, 1)])]);
    assert_eq!(r.adapter_got(), [data(2)]);
    // What waits goes with its link
    r.controller(&disconnected(7, 0x08));
    assert!(r.adapter_got().is_empty());
    // Not on this host's link, not on none
    r.told();
    r.guest(&audio);
    r.guest(&data(0));
    assert!(r.adapter_got().is_empty());
}

#[test]
fn windows_reset_ends_what_it_had_silently() {
    let mut r = rig();
    r.windows_link(7, KEYBOARD);
    r.guest(&page(MOUSE));
    r.accept();
    r.guest(&name_request(HEADSET));
    r.told();
    r.adapter_got();
    assert!(!r.guest(&cmd(OP_RESET, &[])));
    assert_eq!(r.adapter_got(), [cmd(OP_CREATE_CANCEL, &MOUSE)]);
    r.controller(&address_answer(OP_CREATE_CANCEL, 0, MOUSE));
    assert_eq!(r.adapter_got(), [cmd(OP_DISCONNECT, &[7, 0, 0x13])]);
    r.controller(&status_event(OP_DISCONNECT, 0));
    // The page went through all the same: ended too
    r.controller(&connected(0, 9, MOUSE));
    assert_eq!(r.adapter_got(), [cmd(OP_DISCONNECT, &[9, 0, 0x13])]);
    r.controller(&[ACL, 7, 0x20, 1, 0, 1]);
    r.controller(&completed(&[(7, 1)]));
    r.controller(&disconnected(7, 0x16));
    r.controller(&[EVENT, 0x17, 6, 0x21, 0, 0, 0xD0, 0xA2, 0]);
    r.controller(&disconnected(9, 0x16));
    assert!(r.told().is_empty());
    assert!(r.io.primary.is_empty());
}

#[test]
fn a_reset_of_the_adapter_ends_what_windows_had() {
    let mut r = rig();
    r.windows_link(7, KEYBOARD);
    r.guest(&page(MOUSE));
    r.told();
    r.primary(&cmd(OP_RESET, &[]));
    assert_eq!(r.told(), [disconnected(7, LOCAL_HOST_TERMINATED), connected(PAGE_TIMEOUT, 0, MOUSE)]);
    assert_eq!(r.io.changes, [false]);
    assert!(!r.b.any_link());
}

#[test]
fn both_hosts_events_are_turned_on() {
    let mut r = rig();
    r.primary(&cmd(OP_SET_EVENT_MASK, &[0, 0, 0, 0, 0, 0, 0, 0x20]));
    let sent = r.adapter_got().remove(0);
    let mask = u64::from_le_bytes(sent[4..12].try_into().unwrap());
    // LE Meta, this host's; IO Capability Request and the others, Windows'
    for code in [0x3E, 0x03, 0x16, 0x17, 0x18, 0x2F, 0x31, 0x33, 0x36] {
        assert_ne!(mask & 1 << (code - 1), 0, "{code:02x}");
    }
    assert_eq!(mask & 1 << (0x10 - 1), 0);
}

/// Windows' controller has no Secure Connections until Windows turns them on
#[test]
fn secure_connections_only_when_windows_has_them() {
    let mut key = [&[EVENT, 0x18, 23], &KEYBOARD[..], &[0x55; 16], &[7]].concat();
    let aes = [EVENT, 0x08, 4, 0, 7, 0, 2];
    let mut r = rig();
    r.windows_link(7, KEYBOARD);
    r.controller(&key);
    r.controller(&aes);
    let told = r.told();
    assert_eq!((told[0][25], told[1][6]), (4, 1));
    assert!(!r.guest(&cmd(OP_WRITE_SECURE_CONNECTIONS, &[1])));
    key[25] = 8;
    r.controller(&key);
    r.controller(&aes);
    assert_eq!(r.told(), [key, aes.to_vec()]);
}

#[test]
fn a_voice_link_of_windows_device_is_refused() {
    let mut r = rig();
    r.windows_link(7, KEYBOARD);
    r.controller(&[&[EVENT, 0x04, 10], &KEYBOARD[..], &[0, 0, 0, 2]].concat());
    assert_eq!(r.adapter_got(), [cmd(super::super::voice::OP_REJECT, &[&KEYBOARD[..], &[LIMITED_RESOURCES]].concat())]);
    assert!(r.told().is_empty() && r.io.primary.is_empty());
}

#[test]
fn classic_and_le_links_count_together() {
    let mut r = Rig::new(&["01:23:45:67:89:AB"]);
    r.b.peers[0].address_type = Some(0);
    for n in 0..MAX_LINKS as u8 {
        r.windows_link(1 + n, [n, 1, 1, 1, 1, 1]);
    }
    let mut p = vec![0u8; 25];
    p[4] = 1;
    r.guest(&cmd(0x2011, &[&[0], &r.b.peers[0].raw[..]].concat()));
    r.guest(&cmd(0x200D, &p));
    assert_eq!(r.told(), [status_event(0x200D, DISALLOWED)]);
}

// ---- connections that devices start -------------------------------------

/// Each device's own connection goes to one host, and the other does not
/// hear of it
#[test]
fn a_request_goes_to_the_owner_of_the_device() {
    let to = |windows_scans: u8, prepare: &dyn Fn(&mut Rig)| {
        let mut r = Rig::new(&["00:A2:D0:00:00:20"]);
        r.set_up();
        r.windows_scans(windows_scans);
        r.b.set_host_devices(&HostDevices::default());
        prepare(&mut r);
        r.io.clear();
        r.controller(&request(MOUSE));
        match (&r.io.guest[..], &r.io.primary[..], &r.io.phy[..]) {
            ([one], [], []) if *one == request(MOUSE) => Some(Owner::Windows),
            ([], [one], []) if *one == request(MOUSE) => Some(Owner::BlueCaster),
            ([], [], [one]) if *one == answer(OP_REJECT_CONNECTION, MOUSE, LIMITED_RESOURCES) => None,
            other => panic!("{other:02x?}"),
        }
    };
    let audio = || HostDevices { audio: vec!["00:A2:D0:00:00:21".into()], paired: Vec::new() };
    let paired = || HostDevices { audio: Vec::new(), paired: vec!["00:A2:D0:00:00:21".into()] };
    let windows = |r: &mut Rig| r.b.set_windows_devices(&["00:A2:D0:00:00:21".into()]);
    // Nobody knows it: Windows' only while it is connectable and discoverable
    for (scans, owner) in [(0, Owner::BlueCaster), (1, Owner::BlueCaster), (2, Owner::BlueCaster), (3, Owner::Windows)]
    {
        assert_eq!(to(scans, &|_| ()), Some(owner), "{scans}");
    }
    // Windows paired with it; not while Windows takes no connections, and
    // then this host does not get it either
    assert_eq!(to(2, &windows), Some(Owner::Windows));
    assert_eq!(to(0, &windows), None);
    // Saved here, or paired
    assert_eq!(to(3, &|r| r.b.set_host_devices(&audio())), Some(Owner::BlueCaster));
    assert_eq!(to(3, &|r| r.b.set_host_devices(&paired())), Some(Owner::BlueCaster));
    // Both have it: saved audio devices stay here, others go to Windows
    let both = |ours: HostDevices| {
        move |r: &mut Rig| {
            r.b.set_host_devices(&ours);
            r.b.set_windows_devices(&["00:A2:D0:00:00:21".into()]);
        }
    };
    assert_eq!(to(2, &both(audio())), Some(Owner::BlueCaster));
    assert_eq!(to(2, &both(paired())), Some(Owner::Windows));
}

#[test]
fn a_listed_device_is_windows() {
    let mut r = Rig::new(&["00:A2:D0:00:00:21"]);
    r.windows_scans(2);
    r.controller(&request(MOUSE));
    assert_eq!(r.told(), [request(MOUSE)]);
}

/// A keyboard paired through the share comes back by itself
#[test]
fn windows_device_reconnects() {
    let mut r = rig();
    r.set_up();
    r.windows_scans(2);
    r.windows_link(7, KEYBOARD);
    r.controller(&link_key(KEYBOARD));
    assert_eq!(r.io.windows_devices, [["00:A2:D0:00:00:20".to_owned()]]);
    // The same key again is no change
    r.controller(&link_key(KEYBOARD));
    assert_eq!(r.io.windows_devices.len(), 1);
    r.controller(&disconnected(7, 0x13));
    r.io.clear();

    r.controller(&request(KEYBOARD));
    assert_eq!(r.told(), [request(KEYBOARD)]);
    // Windows takes it as a peripheral: this adapter stays the central
    r.guest(&answer(OP_ACCEPT_CONNECTION, KEYBOARD, 1));
    assert_eq!(r.adapter_got(), [answer(OP_ACCEPT_CONNECTION, KEYBOARD, 0)]);
    r.accept_answer();
    assert_eq!(r.told(), [status_event(OP_ACCEPT_CONNECTION, 0)]);
    // Before the link is complete: the role change and the link key
    let role = [&[EVENT, 0x12, 8, 0], &KEYBOARD[..], &[0]].concat();
    let key = [&[EVENT, 0x17, 6], &KEYBOARD[..]].concat();
    r.controller(&role);
    r.controller(&key);
    r.controller(&connected(0, 9, KEYBOARD));
    assert_eq!(r.told(), [role, key, connected(0, 9, KEYBOARD)]);
    assert_eq!(r.io.changes, [true]);
    assert!(r.io.primary.is_empty());
    assert_eq!(r.b.classic.owner(9), Some(Owner::Windows));
}

#[test]
fn windows_turns_a_device_away() {
    let mut r = rig();
    r.windows_scans(3);
    r.controller(&request(MOUSE));
    r.told();
    r.guest(&answer(OP_REJECT_CONNECTION, MOUSE, 0x0F));
    assert_eq!(r.adapter_got(), [answer(OP_REJECT_CONNECTION, MOUSE, 0x0F)]);
    r.accept_answer();
    r.told();
    r.controller(&connected(0x0F, 0, MOUSE));
    assert_eq!(r.told(), [connected(0x0F, 0, MOUSE)]);
    assert!(r.io.primary.is_empty() && r.b.classic.incoming.is_empty());
    // An answer nobody waits for
    r.guest(&answer(OP_ACCEPT_CONNECTION, MOUSE, 0));
    assert_eq!(r.told(), [status_event(OP_ACCEPT_CONNECTION, UNKNOWN_CONNECTION)]);
    r.guest(&cmd(OP_ACCEPT_CONNECTION, &MOUSE));
    assert_eq!(r.told(), [status_event(OP_ACCEPT_CONNECTION, UNKNOWN_CONNECTION)]);
    assert!(r.adapter_got().is_empty());
}

/// A host that does not answer: the broker does
#[test]
fn a_request_nobody_answers_is_turned_away() {
    for windows in [true, false] {
        let mut r = rig();
        r.windows_scans(if windows { 3 } else { 0 });
        r.controller(&request(MOUSE));
        r.advance(2_900);
        r.step();
        assert!(r.adapter_got().is_empty());
        r.advance(200);
        r.step();
        assert_eq!(r.adapter_got(), [answer(OP_REJECT_CONNECTION, MOUSE, LIMITED_RESOURCES)]);
        r.io.clear();
        r.accept_answer_to(OP_REJECT_CONNECTION);
        // Too late
        if windows {
            r.guest(&answer(OP_ACCEPT_CONNECTION, MOUSE, 0));
            assert_eq!(r.told(), [status_event(OP_ACCEPT_CONNECTION, UNKNOWN_CONNECTION)]);
        }
        r.controller(&connected(LIMITED_RESOURCES, 0, MOUSE));
        let ended = vec![connected(0x10, 0, MOUSE)];
        assert_eq!(
            (r.told(), std::mem::take(&mut r.io.primary)),
            if windows { (ended, vec![]) } else { (vec![], ended) }
        );
    }
}

#[test]
fn a_request_that_never_ends_is_given_up() {
    let mut r = rig();
    r.windows_scans(3);
    r.controller(&request(MOUSE));
    r.guest(&answer(OP_ACCEPT_CONNECTION, MOUSE, 0));
    r.accept_answer();
    r.told();
    r.advance(20_100);
    r.step();
    assert_eq!(r.told(), [connected(0x10, 0, MOUSE)]);
    assert!(r.b.classic.incoming.is_empty());
    // The device gave up before the answer
    r.controller(&request(MOUSE));
    r.guest(&answer(OP_ACCEPT_CONNECTION, MOUSE, 0));
    r.controller(&status_event(OP_ACCEPT_CONNECTION, UNKNOWN_CONNECTION));
    assert!(r.b.classic.incoming.is_empty());
}

#[test]
fn no_room_for_another_of_windows() {
    let mut r = rig();
    r.windows_scans(3);
    for n in 0..MAX_LINKS as u8 {
        r.windows_link(1 + n, [n, 1, 1, 1, 1, 1]);
    }
    r.controller(&request(MOUSE));
    assert_eq!(r.adapter_got(), [answer(OP_REJECT_CONNECTION, MOUSE, LIMITED_RESOURCES)]);
    r.accept_answer_to(OP_REJECT_CONNECTION);
    r.controller(&connected(LIMITED_RESOURCES, 0, MOUSE));
    assert!(r.told().is_empty() && r.io.primary.is_empty());
}

#[test]
fn windows_leaves_before_it_answers() {
    let mut r = rig();
    r.set_up();
    r.windows_scans(3);
    r.accept_answer_to(OP_WRITE_SCAN_ENABLE);
    r.b.pump_all(&mut r.io);
    r.io.clear();
    // Not answered, and answered
    for accepted in [false, true] {
        r.windows_scans(3);
        r.b.pump_all(&mut r.io);
        r.controller(&request(MOUSE));
        if accepted {
            r.guest(&answer(OP_ACCEPT_CONNECTION, MOUSE, 0));
            r.b.pump_all(&mut r.io);
        }
        r.io.clear();
        r.b.guest_closed(&mut r.io);
        r.b.pump_all(&mut r.io);
        let rejects = r.adapter_got().iter().filter(|p| u16_at(p, 1) == OP_REJECT_CONNECTION).count();
        assert_eq!(rejects, usize::from(!accepted));
        r.controller(&if accepted { connected(0, 9, MOUSE) } else { connected(0x0D, 0, MOUSE) });
        r.b.pump_all(&mut r.io);
        // The link made meanwhile is ended
        let ends = r.adapter_got().iter().filter(|p| u16_at(p, 1) == OP_DISCONNECT).count();
        assert_eq!(ends, usize::from(accepted));
        assert!(r.told().is_empty() && r.io.primary.is_empty());
        if accepted {
            r.controller(&disconnected(9, 0x16));
            assert!(r.io.primary.is_empty());
        }
    }
}

#[test]
fn windows_pages_a_device_that_connects_by_itself() {
    let mut r = rig();
    r.windows_scans(2);
    // Its page waits behind this host's
    r.primary(&page(HEADSET));
    r.guest(&page(MOUSE));
    r.controller(&request(MOUSE));
    assert_eq!(r.io.guest.last(), Some(&request(MOUSE)));
    r.guest(&answer(OP_ACCEPT_CONNECTION, MOUSE, 0));
    r.b.pump_all(&mut r.io);
    r.told();
    r.controller(&connected(0, 9, MOUSE));
    r.step();
    assert_eq!(r.told(), [connected(0, 9, MOUSE), connected(ALREADY_EXISTS, 0, MOUSE)]);
    assert_eq!(r.b.classic.owner(9), Some(Owner::Windows));
}

#[test]
fn a_device_this_host_pages_is_not_windows_to_answer() {
    let mut r = rig();
    r.windows_scans(3);
    r.controller(&request(MOUSE));
    r.told();
    r.primary(&page(MOUSE));
    // The page waits until the device was turned away
    assert_eq!(r.adapter_got(), [answer(OP_REJECT_CONNECTION, MOUSE, LIMITED_RESOURCES)]);
    r.accept_answer_to(OP_REJECT_CONNECTION);
    r.controller(&connected(LIMITED_RESOURCES, 0, MOUSE));
    assert_eq!(r.told(), [connected(NOT_YOURS, 0, MOUSE)]);
    r.step();
    assert_eq!(r.adapter_got(), [page(MOUSE)]);
}

/// Nothing of Windows' starts while a device connects by itself
#[test]
fn a_request_holds_windows_pages() {
    let mut r = rig();
    r.controller(&request(HEADSET));
    assert_eq!(r.io.primary, [request(HEADSET)]);
    r.guest(&page(MOUSE));
    assert!(r.adapter_got().is_empty());
    r.primary(&answer(OP_ACCEPT_CONNECTION, HEADSET, 0));
    assert_eq!(r.adapter_got(), [answer(OP_ACCEPT_CONNECTION, HEADSET, 0)]);
    r.accept_answer_to(OP_ACCEPT_CONNECTION);
    r.controller(&connected(0, 8, HEADSET));
    assert_eq!(r.io.primary.last(), Some(&connected(0, 8, HEADSET)));
    r.advance(SETUP.as_millis() as u64);
    r.step();
    assert_eq!(r.adapter_got(), [sent_page(MOUSE)]);
}

#[test]
fn windows_devices_are_forgotten_with_their_key() {
    let mut r = rig();
    let paired = |r: &mut Rig| {
        r.windows_link(7, MOUSE);
        r.controller(&link_key(MOUSE));
        r.io.clear();
    };
    let nobody: [Vec<String>; 1] = [vec![]];
    // Windows has no key any more
    paired(&mut r);
    r.guest(&cmd(OP_LINK_KEY_NEGATIVE, &MOUSE));
    assert_eq!(r.io.windows_devices, nobody);
    r.b.pump_all(&mut r.io);
    r.controller(&disconnected(7, 0x13));
    // This host paired with it
    paired(&mut r);
    r.controller(&disconnected(7, 0x13));
    r.controller(&link_key(MOUSE));
    assert_eq!(r.io.windows_devices, nobody);
    assert_eq!(r.io.primary, [link_key(MOUSE)]);
    // The oldest goes first
    for n in 0..70 {
        r.b.windows_paired(&mut r.io, [n, 0, 0, 0, 0, 0]);
    }
    let known = r.io.windows_devices.last().unwrap();
    assert_eq!((known.len(), &known[0][15..]), (64, "06"));
}

#[test]
fn scans_give_way_to_audio() {
    let mut r = rig();
    r.set_up();
    r.guest(&cmd(OP_WRITE_SCAN_ENABLE, &[2]));
    r.guest(&cmd(0x0C1C, &[0x12, 0, 0x12, 0]));
    r.b.pump_all(&mut r.io);
    let intervals = |r: &mut Rig| -> Vec<u16> {
        r.b.pump_all(&mut r.io);
        r.adapter_got().iter().filter(|p| u16_at(p, 1) == 0x0C1C).map(|p| u16_at(p, 4)).collect()
    };
    assert_eq!(intervals(&mut r), [0x400]);
    r.host_link(8, HEADSET);
    let mut packet = vec![ACL, 8, 0x20, 0x58, 0x02];
    packet.resize(5 + 600, 0);
    for _ in 0..100 {
        r.primary(&packet);
        r.advance(20);
        r.step();
    }
    assert_eq!(intervals(&mut r).last(), Some(&0x800));
    // The stream ended
    r.advance(10_000);
    r.step();
    assert_eq!(intervals(&mut r), [0x400]);
}
