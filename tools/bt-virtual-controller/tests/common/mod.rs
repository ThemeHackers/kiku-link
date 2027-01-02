//! Hosts that say what a test tells them to, and keep what they hear.
#![allow(dead_code)] // each test file uses a part of it

use std::collections::VecDeque;

use bt_virtual_controller::codes::{event, h4, le_event};
use bt_virtual_controller::commands::*;
use bt_virtual_controller::{
    BdAddr, Config, ControllerId, Fault, FaultId, LeConfig, LeLinkState, Link, LinkState, Rule, Time, What,
};

pub const A: usize = 0;
pub const B: usize = 1;

/// Both scans
const CONNECTABLE: u8 = 3;

pub struct Net {
    pub link: Link,
    heard: Vec<VecDeque<Vec<u8>>>,
    pub notes: Vec<What>,
}

pub fn address(i: usize) -> BdAddr {
    format!("00:A2:D0:00:00:0{}", i + 1).parse().unwrap()
}

/// An address as HCI carries it
pub fn wire(i: usize) -> Vec<u8> {
    let mut bytes = address(i).0.to_vec();
    bytes.reverse();
    bytes
}

pub fn ms(n: u64) -> Time {
    Time::from_millis(n)
}

pub fn u16_at(bytes: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([bytes[i], bytes[i + 1]])
}

impl Net {
    /// Controllers as they are after a reset
    pub fn bare(count: usize, change: impl Fn(&mut Config)) -> Net {
        let mut link = Link::new();
        for i in 0..count {
            let mut config = Config::new(address(i));
            change(&mut config);
            let id = link.add(config).unwrap();
            link.connect_host(id);
        }
        Net { link, heard: vec![VecDeque::new(); count], notes: Vec::new() }
    }

    /// Two that hear every event, can be found and pair with SSP
    pub fn new() -> Net {
        Net::with(2, |_| {})
    }

    pub fn with(count: usize, change: impl Fn(&mut Config)) -> Net {
        let mut net = Net::bare(count, change);
        for i in 0..count {
            net.done(i, SET_EVENT_MASK, &[0xFF; 8]);
            net.done(i, WRITE_SIMPLE_PAIRING_MODE, &[1]);
            net.done(i, WRITE_SCAN_ENABLE, &[CONNECTABLE]);
            net.done(i, WRITE_DEFAULT_LINK_POLICY, &[5, 0]);
        }
        net
    }

    /// Dual-mode controllers that hear every event of LE too
    pub fn le(count: usize, change: impl Fn(&mut Config)) -> Net {
        let mut net = Net::with(count, |config| {
            config.le = Some(LeConfig::default());
            change(config);
        });
        for i in 0..count {
            net.done(i, LE_SET_EVENT_MASK, &[0xFF; 8]);
        }
        net
    }

    /// What LE can do without extended advertising
    pub fn le_legacy(count: usize) -> Net {
        Net::le(count, |c| c.le.as_mut().unwrap().extended_advertising = false)
    }

    fn collect(&mut self) {
        for (i, heard) in self.heard.iter_mut().enumerate() {
            heard.extend(self.link.to_host(ControllerId(i)));
        }
        self.notes.extend(self.link.notes().map(|n| n.what));
    }

    pub fn send(&mut self, i: usize, packet: &[u8]) {
        self.link.from_host(ControllerId(i), packet).unwrap();
        self.collect();
    }

    pub fn command(&mut self, i: usize, opcode: u16, params: &[u8]) {
        let head = [&[h4::COMMAND][..], &opcode.to_le_bytes(), &[params.len() as u8]].concat();
        self.send(i, &[&head, params].concat());
    }

    /// A command that is done at once: what it returns, status first
    pub fn result(&mut self, i: usize, opcode: u16, params: &[u8]) -> Vec<u8> {
        self.command(i, opcode, params);
        let answer = self.event(i, event::COMMAND_COMPLETE);
        assert_eq!((answer[0], u16_at(&answer, 1)), (1, opcode));
        answer[3..].to_vec()
    }

    /// ... and that succeeds
    pub fn done(&mut self, i: usize, opcode: u16, params: &[u8]) -> Vec<u8> {
        let result = self.result(i, opcode, params);
        assert_eq!(result[0], 0, "command 0x{opcode:04X}");
        result[1..].to_vec()
    }

    /// The status of a command whose outcome is an event
    pub fn status(&mut self, i: usize, opcode: u16, params: &[u8]) -> u8 {
        self.command(i, opcode, params);
        let answer = self.event(i, event::COMMAND_STATUS);
        assert_eq!((answer[1], u16_at(&answer, 2)), (1, opcode));
        answer[0]
    }

    pub fn start(&mut self, i: usize, opcode: u16, params: &[u8]) {
        assert_eq!(self.status(i, opcode, params), 0, "command 0x{opcode:04X}");
    }

    /// What the host hears next has to be this event: its parameters
    #[track_caller]
    pub fn event(&mut self, i: usize, code: u8) -> Vec<u8> {
        let packet = self.heard[i].pop_front().unwrap_or_else(|| panic!("no event 0x{code:02X} for host {i}"));
        assert_eq!(packet[..2], [h4::EVENT, code], "host {i} heard {packet:02X?}");
        assert_eq!(usize::from(packet[2]), packet.len() - 3);
        packet[3..].to_vec()
    }

    /// The next packet is data: its handle with flags, and the data
    #[track_caller]
    pub fn data(&mut self, i: usize) -> (u16, Vec<u8>) {
        let packet = self.heard[i].pop_front().unwrap_or_else(|| panic!("no data for host {i}"));
        assert_eq!(packet[0], h4::ACL, "host {i} heard {packet:02X?}");
        assert_eq!(usize::from(u16_at(&packet, 3)), packet.len() - 5);
        (u16_at(&packet, 1), packet[5..].to_vec())
    }

    /// The next packet, whatever it is
    #[track_caller]
    pub fn packet(&mut self, i: usize) -> Vec<u8> {
        self.heard[i].pop_front().unwrap_or_else(|| panic!("no packet for host {i}"))
    }

    /// All packets heard by now
    pub fn packets(&mut self, i: usize) -> impl Iterator<Item = Vec<u8>> {
        self.heard[i].drain(..)
    }

    #[track_caller]
    pub fn silent(&self, i: usize) {
        assert!(self.heard[i].is_empty(), "host {i} heard {:02X?}", self.heard[i]);
    }

    pub fn wait(&mut self, time: Time) {
        self.link.advance(self.link.now() + time);
        self.collect();
    }

    pub fn install(&mut self, i: usize, rule: Rule) -> FaultId {
        self.link.install(ControllerId(i), rule)
    }

    pub fn once(&mut self, i: usize, fault: Fault) {
        self.install(i, Rule::once(fault));
    }

    pub fn state(&self, i: usize) -> Option<LinkState> {
        self.link.controllers()[i].links().next()
    }

    pub fn le_state(&self, i: usize) -> Option<LeLinkState> {
        self.link.controllers()[i].le_links().next()
    }

    /// The next event is this one of LE: its parameters after the subevent
    #[track_caller]
    pub fn le_event(&mut self, i: usize, subevent: u8) -> Vec<u8> {
        let params = self.event(i, event::LE_META);
        assert_eq!(params[0], subevent, "host {i} heard {params:02X?}");
        params[1..].to_vec()
    }

    // --- Common steps

    /// Advertises with the older commands: type, own address type, peer
    pub fn advertise(&mut self, i: usize, kind: u8, own: u8, peer: usize) {
        let params = [&[0xA0, 0, 0xA0, 0, kind, own, 0][..], &wire(peer), &[7, 0]].concat();
        self.done(i, LE_SET_ADVERTISING_PARAMETERS, &params);
        self.done(i, LE_SET_ADVERTISING_ENABLE, &[1]);
    }

    /// Advertises with an extended set, 100 ms apart
    pub fn advertise_set(&mut self, i: usize, handle: u8, properties: u16, peer: usize) {
        self.done(i, LE_SET_EXTENDED_ADVERTISING_PARAMETERS, &set_parameters(handle, properties, peer));
        self.done(i, LE_SET_EXTENDED_ADVERTISING_ENABLE, &[1, 1, handle, 0, 0, 0]);
    }

    /// The outcome of a connection, in the enhanced event: the handle
    #[track_caller]
    pub fn le_connected(&mut self, i: usize) -> u16 {
        let complete = self.le_event(i, le_event::ENHANCED_CONNECTION_COMPLETE);
        assert_eq!(complete[0], 0);
        u16_at(&complete, 1)
    }

    /// A connects to B, which advertises: both handles
    pub fn le_connect(&mut self) -> (u16, u16) {
        self.advertise(B, 0, 0, A);
        self.start(A, LE_CREATE_CONNECTION, &le_create(0, 0, B));
        self.wait(ms(100));
        (self.le_connected(A), self.le_connected(B))
    }

    /// A encrypts and B's host has the key
    pub fn le_encrypt(&mut self, (a, b): (u16, u16), key: [u8; 16]) {
        self.start(A, LE_ENABLE_ENCRYPTION, &enable_encryption(a, key));
        self.le_event(B, le_event::LONG_TERM_KEY_REQUEST);
        self.done(B, LE_LONG_TERM_KEY_REPLY, &[&b.to_le_bytes()[..], &key].concat());
    }

    /// Create Connection, which lets the other become the central
    pub fn page(&mut self, from: usize, to: usize) {
        self.start(from, CREATE_CONNECTION, &create_connection(to));
    }

    /// The host connects and the other accepts: both handles
    pub fn connect(&mut self, from: usize, to: usize) -> (u16, u16) {
        self.page(from, to);
        self.event(to, event::CONNECTION_REQUEST);
        self.start(to, ACCEPT_CONNECTION_REQUEST, &[&wire(from)[..], &[1]].concat());
        (self.connected(from), self.connected(to))
    }

    #[track_caller]
    pub fn connected(&mut self, i: usize) -> u16 {
        let complete = self.event(i, event::CONNECTION_COMPLETE);
        assert_eq!(complete[0], 0);
        u16_at(&complete, 1)
    }

    /// Just Works from A on a link without keys: the key both got
    pub fn pair(&mut self, handle: u16) -> Vec<u8> {
        self.start(A, AUTHENTICATION_REQUESTED, &handle.to_le_bytes());
        self.event(A, event::LINK_KEY_REQUEST);
        self.done(A, LINK_KEY_REQUEST_NEGATIVE_REPLY, &wire(B));
        self.capabilities([3, 0, 0], [3, 0, 0]);
        for (i, other) in [(A, B), (B, A)] {
            self.event(i, event::USER_CONFIRMATION_REQUEST);
            self.done(i, USER_CONFIRMATION_REQUEST_REPLY, &wire(other));
        }
        let key = self.paired(A);
        assert_eq!(self.paired(B), key);
        assert_eq!(self.event(A, event::AUTHENTICATION_COMPLETE)[0], 0);
        key[..16].to_vec()
    }

    /// Both hosts tell what they can: capability, OOB, requirements
    pub fn capabilities(&mut self, a: [u8; 3], b: [u8; 3]) {
        self.event(A, event::IO_CAPABILITY_REQUEST);
        self.done(A, IO_CAPABILITY_REQUEST_REPLY, &[&wire(B)[..], &a].concat());
        assert_eq!(self.event(B, event::IO_CAPABILITY_RESPONSE)[6..], a);
        self.event(B, event::IO_CAPABILITY_REQUEST);
        self.done(B, IO_CAPABILITY_REQUEST_REPLY, &[&wire(A)[..], &b].concat());
        assert_eq!(self.event(A, event::IO_CAPABILITY_RESPONSE)[6..], b);
    }

    /// The link key and its type
    #[track_caller]
    pub fn paired(&mut self, i: usize) -> Vec<u8> {
        assert_eq!(self.event(i, event::SIMPLE_PAIRING_COMPLETE)[0], 0);
        self.event(i, event::LINK_KEY_NOTIFICATION)[6..].to_vec()
    }

    pub fn acl(&mut self, i: usize, handle: u16, boundary: u16, data: &[u8]) {
        let head = [(handle | boundary << 12).to_le_bytes(), (data.len() as u16).to_le_bytes()].concat();
        self.send(i, &[&[h4::ACL][..], &head, data].concat());
    }
}

/// DM1 to DH5, scan repetition R1, no clock offset, role switch allowed
pub fn create_connection(to: usize) -> Vec<u8> {
    [&wire(to)[..], &[0x18, 0xCC, 1, 0, 0, 0, 1]].concat()
}

pub fn encryption(handle: u16, on: bool) -> Vec<u8> {
    [&handle.to_le_bytes()[..], &[u8::from(on)]].concat()
}

/// Parameters of an extended set: 160 slots, 1M, SID 5, tells of scans
pub fn set_parameters(handle: u8, properties: u16, peer: usize) -> Vec<u8> {
    let head = [&[handle][..], &properties.to_le_bytes(), &[0xA0, 0, 0, 0xA0, 0, 0, 7, 0, 0]].concat();
    [&head[..], &wire(peer), &[0, 0x7F, 1, 0, 1, 5, 1]].concat()
}

/// 30 to 50 ms, latency 0, 5 s
const PARAMETERS: [u8; 12] = [24, 0, 40, 0, 0, 0, 0xF4, 1, 0, 0, 0, 0];

/// The filter policy, the own address type, and whom
pub fn le_create(filter: u8, own: u8, to: usize) -> Vec<u8> {
    [&[0x60, 0, 0x30, 0, filter, 0][..], &wire(to), &[own], &PARAMETERS].concat()
}

pub fn extended_create(filter: u8, own: u8, to: usize) -> Vec<u8> {
    [&[filter, own, 0][..], &wire(to), &[1, 0x60, 0, 0x30, 0], &PARAMETERS].concat()
}

pub fn enable_encryption(handle: u16, key: [u8; 16]) -> Vec<u8> {
    [&handle.to_le_bytes()[..], &[7; 8], &[9, 1], &key].concat()
}

/// Shortest and longest interval, latency, timeout
pub fn update(handle: u16, [min, max, latency, timeout]: [u16; 4]) -> Vec<u8> {
    [handle, min, max, latency, timeout, 0, 0].iter().flat_map(|v| v.to_le_bytes()).collect()
}
