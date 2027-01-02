//! What the controllers tell of a link: who made the device's, how well the
//! link does, and the clock a stream may follow. Nothing depends on an
//! answer: a command the controller refuses is not sent again for the links
//! there are, one it does not answer never.
//!
//! Also here, as they go with the stream: no sniff mode while it plays, and
//! the central's role for a stream that follows the link's clock; and with
//! the voice link, after which the link gets its packet types again. A link
//! the device opened gets them with its first stream.

use std::collections::VecDeque;
use std::time::Duration;

use bt_proto::hci::{Command, Event, Role, opcode, status};

use crate::Time;
use crate::hci::Commands;
use crate::link::PACKET_TYPES;

/// One round of readings. The first has them all; then the channel map and
/// the others take turns.
const POLL: Duration = Duration::from_millis(2500);
/// How long the device may take to give up the central's role
const CENTRAL_TIMEOUT: Duration = Duration::from_secs(1);

const POLICY_SNIFF: u16 = 0x0004;

/// The poll interval of [`Details::short_poll`], in µs
const SHORT_POLL_US: u32 = 7_500;
/// ... and its data rate in bytes/s: far below a stream's, so that no
/// controller refuses the interval over it
const SHORT_POLL_RATE: u32 = 20_000;
const SERVICE_GUARANTEED: u8 = 2;

/// One thing told of a link; None: the controller did not say
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Detail {
    /// The device's controller
    Version {
        lmp: u8,
        company: u16,
        subversion: u16,
    },
    /// The device's LMP features, page 0
    Features([u8; 8]),
    /// In slots
    SupervisionTimeout(Option<u16>),
    Rssi(Option<i8>),
    LinkQuality(Option<u8>),
    /// Packets given up in a row
    FailedContacts(Option<u16>),
    /// The channels the link hops over (all with adaptive hopping off)
    Channels {
        adaptive: bool,
        map: Option<[u8; 10]>,
    },
    /// The central's clock, in units of 312.5 µs (28 bits)
    Clock(Option<u32>),
    /// Mode (0 active, 2 sniff) and its interval in slots
    Mode {
        mode: u8,
        interval: u16,
    },
    /// The device keeps the central's role (HCI status; None: no answer)
    StaysCentral(Option<u8>),
    /// The end of [`Details::short_poll`] (HCI status)
    ShortPoll(u8),
    /// The link's packet types were set again (HCI status, the types)
    PacketTypes(u8, u16),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Output {
    Command(Command),
    Told {
        handle: u16,
        detail: Detail,
    },
    /// The controller does not have a command (HCI status), or never
    /// answers it (None)
    Missing {
        opcode: u16,
        status: Option<u8>,
    },
}

/// The commands sent here, and their bits in Read Local Supported Commands
const COMMANDS: [(u16, usize, u8); 11] = [
    (opcode::CHANGE_CONNECTION_PACKET_TYPE, 1, 6),
    (opcode::READ_REMOTE_SUPPORTED_FEATURES, 2, 5),
    (opcode::READ_REMOTE_VERSION, 2, 7),
    (opcode::QOS_SETUP, 4, 6),
    (opcode::WRITE_LINK_POLICY_SETTINGS, 5, 2),
    (opcode::READ_LINK_SUPERVISION_TIMEOUT, 11, 0),
    (opcode::READ_FAILED_CONTACT_COUNTER, 15, 2),
    (opcode::READ_LINK_QUALITY, 15, 4),
    (opcode::READ_RSSI, 15, 5),
    (opcode::READ_AFH_CHANNEL_MAP, 15, 6),
    (opcode::READ_CLOCK, 15, 7),
];

/// Whether a command only reads or tunes: one the controller leaves
/// unanswered says nothing about the controller
pub fn is_optional(opcode: u16) -> bool {
    COMMANDS.iter().any(|c| c.0 == opcode)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Round {
    First,
    Channels,
    Others,
}

#[derive(Debug)]
struct Link {
    handle: u16,
    poll_at: Option<Time>,
    /// What the next round reads
    round: Round,
    clock_wanted: bool,
    /// The central's role was asked for: until when
    central_asked: Option<Time>,
    sniff_off: bool,
    /// A voice link is up beside it
    voice: bool,
    /// The device opened the link
    by_device: bool,
    /// Its packet types were named since: by [`Details::on_playing`]
    typed: bool,
}

#[derive(Debug, Default)]
pub struct Details {
    links: Vec<Link>,
    commands: Commands,
    /// What links may do ([`crate::hci::ControllerInfo`])
    policy: u16,
    /// Commands the controller refused, or did not answer (true)
    missing: Vec<(u16, bool)>,
    /// Those not sent now
    paused: Vec<u16>,
    out: VecDeque<Output>,
}

impl Details {
    pub fn on_ready(&mut self, commands: Commands, policy: u16) {
        (self.commands, self.policy) = (commands, policy);
    }

    pub fn next_output(&mut self) -> Option<Output> {
        self.out.pop_front()
    }

    fn has(&self, opcode: u16) -> bool {
        // Every controller has to have this one, listed or not
        let listed = opcode == opcode::READ_REMOTE_SUPPORTED_FEATURES
            || COMMANDS.iter().find(|c| c.0 == opcode).is_some_and(|&(_, octet, bit)| self.commands.lists(octet, bit));
        listed && !self.paused.contains(&opcode)
    }

    fn link(&mut self, handle: u16) -> Option<&mut Link> {
        self.links.iter_mut().find(|l| l.handle == handle)
    }

    fn send(&mut self, opcode: u16, handle: u16, more: &[u8]) {
        if self.has(opcode) {
            let params = [&handle.to_le_bytes(), more].concat();
            self.out.push_back(Output::Command(Command::Raw { opcode, params }));
        }
    }

    fn told(&mut self, handle: u16, detail: Detail) {
        if self.links.iter().any(|l| l.handle == handle) {
            self.out.push_back(Output::Told { handle, detail });
        }
    }

    /// A link is up, opened by the device or by this side
    pub fn on_link_up(&mut self, handle: u16, by_device: bool) {
        self.on_link_down(handle);
        self.links.push(Link {
            handle,
            poll_at: None,
            round: Round::First,
            clock_wanted: false,
            central_asked: None,
            sniff_off: false,
            voice: false,
            by_device,
            typed: false,
        });
    }

    pub fn on_link_down(&mut self, handle: u16) {
        self.links.retain(|l| l.handle != handle);
    }

    /// The A2DP connection is up: the readings begin
    pub fn on_connected(&mut self, now: Time, handle: u16) {
        if self.link(handle).is_some_and(|l| l.poll_at.replace(now + POLL).is_none()) {
            // Those refused get one more try with each device; one without an
            // answer had held up all others
            let missing = &self.missing;
            self.paused.retain(|p| missing.contains(&(*p, true)));
            self.send(opcode::READ_REMOTE_VERSION, handle, &[]);
            self.send(opcode::READ_LINK_SUPERVISION_TIMEOUT, handle, &[]);
            self.send(opcode::READ_REMOTE_SUPPORTED_FEATURES, handle, &[]);
        }
    }

    /// A stream needs every slot: no sniff mode while it plays
    pub fn on_stream(&mut self, handle: u16, plays: bool) {
        if self.policy & POLICY_SNIFF == 0 || self.link(handle).is_none_or(|l| l.sniff_off == plays) {
            return;
        }
        if let Some(l) = self.link(handle) {
            l.sniff_off = plays;
        }
        let policy = if plays { self.policy & !POLICY_SNIFF } else { self.policy };
        self.send(opcode::WRITE_LINK_POLICY_SETTINGS, handle, &policy.to_le_bytes());
    }

    /// The stream to the device plays. Only Create Connection names packet
    /// types, accepting a connection does not: a Barrot adapter carried 82
    /// packets/s on each link the headphones had opened and 187 on those the
    /// PC opened (#1298). So such a link gets them with its first stream.
    pub fn on_playing(&mut self, handle: u16) {
        if self.link(handle).is_some_and(|l| l.by_device && !std::mem::replace(&mut l.typed, true)) {
            self.send(opcode::CHANGE_CONNECTION_PACKET_TYPE, handle, &PACKET_TYPES.to_le_bytes());
        }
    }

    /// Asks for a poll every 7.5 ms. The central polls an idle link every 40
    /// slots (25 ms) unless asked for less, and an RTL8761BU sends nothing
    /// before that poll, also when audio came in meanwhile. Only the central
    /// sets the interval.
    pub fn short_poll(&mut self, handle: u16) {
        if self.link(handle).is_none() {
            return;
        }
        // Flags (none), service type
        let mut params = vec![0, SERVICE_GUARANTEED];
        // Token rate, peak bandwidth, latency, delay variation (any)
        for v in [SHORT_POLL_RATE, SHORT_POLL_RATE, SHORT_POLL_US, u32::MAX] {
            params.extend_from_slice(&v.to_le_bytes());
        }
        self.send(opcode::QOS_SETUP, handle, &params);
    }

    /// A voice link to the device is up: sniff as the headphones like it
    pub fn on_voice(&mut self, handle: u16) {
        if let Some(l) = self.link(handle) {
            l.voice = true;
            self.on_stream(handle, false);
        }
    }

    /// It ended. Some controllers leave the link with fewer packet types
    /// than before, and slow (#86): all are allowed again. With a stream to
    /// `resume`, sniff is off already while that starts.
    pub fn on_voice_ended(&mut self, handle: u16, resume: bool) {
        if self.link(handle).is_some_and(|l| std::mem::take(&mut l.voice)) {
            self.send(opcode::CHANGE_CONNECTION_PACKET_TYPE, handle, &PACKET_TYPES.to_le_bytes());
            if resume {
                self.on_stream(handle, true);
            }
        }
    }

    pub fn read_clock(&mut self, handle: u16) {
        // 1: the piconet's, not the controller's own
        self.send(opcode::READ_CLOCK, handle, &[1]);
    }

    /// The stream follows the link's clock, which is read from now on. The
    /// central sets it: gives true if that role is to be asked for.
    pub fn want_clock(&mut self, now: Time, handle: u16, role: Role) -> bool {
        let Some(l) = self.link(handle) else { return false };
        let first = !std::mem::replace(&mut l.clock_wanted, true);
        if role == Role::Peripheral {
            if first {
                l.central_asked = Some(now + CENTRAL_TIMEOUT);
            }
            return first;
        }
        self.read_clock(handle);
        false
    }

    /// This side stays the peripheral, whose reading of the clock does too
    fn stays_peripheral(&mut self, handle: u16, status: Option<u8>) {
        if self.link(handle).is_some_and(|l| l.central_asked.take().is_some()) {
            self.told(handle, Detail::StaysCentral(status));
            self.read_clock(handle);
        }
    }

    /// Reads the channel map now, out of turn
    pub fn read_channels(&mut self, handle: u16) {
        self.send(opcode::READ_AFH_CHANNEL_MAP, handle, &[]);
    }

    pub fn on_role_changed(&mut self, handle: u16) {
        let Some(l) = self.link(handle) else { return };
        l.central_asked = None;
        let (clock, typed) = (l.clock_wanted, std::mem::take(&mut l.typed));
        if clock {
            self.read_clock(handle);
        }
        if typed {
            // Of the roles before
            self.on_playing(handle);
        }
    }

    pub fn on_role_refused(&mut self, handle: u16, status: u8) {
        self.stays_peripheral(handle, Some(status));
    }

    pub fn on_event(&mut self, event: &Event) {
        match *event {
            Event::RemoteVersion { status: status::SUCCESS, handle, lmp, company, subversion } => {
                self.told(handle, Detail::Version { lmp, company, subversion });
            }
            Event::RemoteFeatures { status: status::SUCCESS, handle, features } => {
                self.told(handle, Detail::Features(features));
            }
            Event::ModeChange { status: status::SUCCESS, handle, mode, interval } => {
                self.told(handle, Detail::Mode { mode, interval });
            }
            Event::PacketTypes { status, handle, types } => self.told(handle, Detail::PacketTypes(status, types)),
            Event::QosSetup { status, handle } => self.told(handle, Detail::ShortPoll(status)),
            _ => {}
        }
    }

    /// `command` succeeded; `params`: the handle again, then what was read
    pub fn on_answered(&mut self, command: &Command, params: &[u8]) {
        let Command::Raw { opcode, params: asked } = command else { return };
        let Some(&[a, b]) = asked.first_chunk() else { return };
        let read = params.get(2..).unwrap_or_default();
        if let Some(detail) = detail(*opcode, read) {
            self.told(u16::from_le_bytes([a, b]), detail);
        }
    }

    /// The controller refused a command, or did not answer it (None)
    pub fn on_refused(&mut self, command: &Command, status: Option<u8>) {
        let Command::Raw { opcode, params } = command else { return };
        if !is_optional(*opcode) {
            return;
        }
        let missing = status.is_none_or(|s| matches!(s, status::UNKNOWN_COMMAND | status::UNSUPPORTED_PARAMETER));
        if missing && !self.paused.contains(opcode) {
            self.paused.push(*opcode);
        }
        if missing && !self.missing.iter().any(|m| m.0 == *opcode) {
            self.missing.push((*opcode, status.is_none()));
            self.out.push_back(Output::Missing { opcode: *opcode, status });
        }
        if let Some(&[a, b]) = params.first_chunk()
            && let Some(detail) = detail(*opcode, &[])
        {
            self.told(u16::from_le_bytes([a, b]), detail);
        }
    }

    pub fn next_timeout(&self) -> Option<Time> {
        self.links.iter().flat_map(|l| [l.poll_at, l.central_asked]).flatten().min()
    }

    pub fn on_timeout(&mut self, now: Time) {
        for i in 0..self.links.len() {
            let l = &mut self.links[i];
            let handle = l.handle;
            if l.central_asked.is_some_and(|t| t <= now) {
                self.stays_peripheral(handle, None);
            }
            let l = &mut self.links[i];
            if l.poll_at.take_if(|t| *t <= now).is_none() {
                continue;
            }
            l.poll_at = Some(now + POLL);
            let clock = l.clock_wanted && l.central_asked.is_none();
            let round = l.round;
            l.round = if round == Round::Channels { Round::Others } else { Round::Channels };
            if round != Round::Others {
                self.send(opcode::READ_AFH_CHANNEL_MAP, handle, &[]);
            }
            if round == Round::Channels {
                continue;
            }
            self.send(opcode::READ_RSSI, handle, &[]);
            self.send(opcode::READ_FAILED_CONTACT_COUNTER, handle, &[]);
            self.send(opcode::READ_LINK_QUALITY, handle, &[]);
            if clock {
                self.read_clock(handle);
            }
        }
    }
}

/// What a reading says, with an answer cut short as one without a value
fn detail(op: u16, read: &[u8]) -> Option<Detail> {
    let u16_le = || read.first_chunk().map(|b| u16::from_le_bytes(*b));
    Some(match op {
        opcode::READ_LINK_SUPERVISION_TIMEOUT => Detail::SupervisionTimeout(u16_le()),
        opcode::READ_FAILED_CONTACT_COUNTER => Detail::FailedContacts(u16_le()),
        opcode::READ_LINK_QUALITY => Detail::LinkQuality(read.first().copied()),
        opcode::READ_RSSI => Detail::Rssi(read.first().map(|b| b.cast_signed())),
        opcode::READ_CLOCK => Detail::Clock(read.first_chunk().map(|b| u32::from_le_bytes(*b) & 0x0FFF_FFFF)),
        opcode::READ_AFH_CHANNEL_MAP => Detail::Channels {
            adaptive: read.first() == Some(&1),
            map: read.get(1..11).and_then(|m| m.try_into().ok()).map(|mut m: [u8; 10]| {
                // There are 79 channels
                m[9] &= 0x7F;
                m
            }),
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: u16 = 0x0B;

    fn details() -> Details {
        let mut d = Details::default();
        // None listed: all are tried
        d.on_ready(Commands::default(), 0x0005);
        d.on_link_up(H, false);
        d
    }

    /// The commands sent since
    fn sent(d: &mut Details) -> Vec<Command> {
        let command = |o| match o {
            Output::Command(c) => Some(c),
            _ => None,
        };
        std::iter::from_fn(|| d.next_output()).filter_map(command).collect()
    }

    fn opcodes(d: &mut Details) -> Vec<u16> {
        sent(d).iter().map(Command::opcode).collect()
    }

    fn answer(d: &mut Details, opcode: u16, read: &[u8]) -> Option<Detail> {
        let command = Command::Raw { opcode, params: vec![H as u8, 0] };
        d.on_answered(&command, &[&[H as u8, 0], read].concat());
        match d.next_output()? {
            Output::Told { handle: H, detail } => Some(detail),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_short_poll_interval_is_asked_for() {
        let mut d = details();
        d.short_poll(H);
        let params = vec![0x0B, 0, 0, 2, 0x20, 0x4E, 0, 0, 0x20, 0x4E, 0, 0, 0x4C, 0x1D, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF];
        assert_eq!(sent(&mut d), [Command::Raw { opcode: 0x0807, params: params.clone() }]);
        d.on_event(&Event::QosSetup { status: 0x11, handle: H });
        assert_eq!(d.next_output(), Some(Output::Told { handle: H, detail: Detail::ShortPoll(0x11) }));
        // No such link
        d.short_poll(H + 1);
        assert_eq!(sent(&mut d), []);
        // Not once the controller turned out not to have it
        d.on_refused(&Command::Raw { opcode: 0x0807, params }, Some(status::UNKNOWN_COMMAND));
        assert_eq!(d.next_output(), Some(Output::Missing { opcode: 0x0807, status: Some(1) }));
        d.short_poll(H);
        assert_eq!(sent(&mut d), []);
        // Nor where it lists others only
        let mut listed = [0xFF; 64];
        listed[4] = 0xBF;
        let mut d = Details::default();
        d.on_ready(Commands(listed), 0x0005);
        d.on_link_up(H, false);
        d.short_poll(H);
        assert_eq!(sent(&mut d), []);
    }

    #[test]
    fn a_connection_is_read_once_and_then_from_time_to_time() {
        let mut d = details();
        d.on_connected(Time::ZERO, H);
        d.on_connected(Time::ZERO, H);
        assert_eq!(opcodes(&mut d), [0x041D, 0x0C36, 0x041B]);
        d.on_timeout(POLL);
        assert_eq!(opcodes(&mut d), [0x1406, 0x1405, 0x1401, 0x1403], "nothing is missing after the first round");
        d.on_timeout(2 * POLL);
        assert_eq!(opcodes(&mut d), [0x1406]);
        d.on_timeout(3 * POLL);
        assert_eq!(opcodes(&mut d), [0x1405, 0x1401, 0x1403]);
        d.on_timeout(4 * POLL);
        assert_eq!(opcodes(&mut d), [0x1406]);
        d.on_link_down(H);
        assert_eq!(d.next_timeout(), None);
        assert_eq!(answer(&mut d, 0x1403, &[1]), None);
    }

    #[test]
    fn a_link_is_put_right_after_a_voice_link() {
        let mut d = details();
        d.on_voice_ended(H, true);
        assert_eq!(opcodes(&mut d), [], "there was none");
        d.on_stream(H, true);
        d.on_stream(H, false);
        sent(&mut d);
        d.on_voice(H);
        assert_eq!(opcodes(&mut d), []);
        d.on_voice_ended(H, true);
        let commands: Vec<_> = sent(&mut d).iter().map(Command::encode).collect();
        assert_eq!(commands, [vec![0x0F, 0x04, 4, 0x0B, 0, 0x18, 0xCC], vec![0x0D, 0x08, 4, 0x0B, 0, 1, 0]]);
        // The stream did not come back before the next one
        d.on_voice(H);
        assert_eq!(opcodes(&mut d), [0x080D]);
        d.on_voice_ended(H, false);
        assert_eq!(opcodes(&mut d), [0x040F]);
        d.on_voice(H);
        d.on_link_down(H);
        d.on_voice_ended(H, true);
        assert_eq!(opcodes(&mut d), []);
    }

    #[test]
    fn readings() {
        let mut d = details();
        assert_eq!(answer(&mut d, 0x0C36, &[0, 0x7D]), Some(Detail::SupervisionTimeout(Some(32000))));
        assert_eq!(answer(&mut d, 0x1403, &[230]), Some(Detail::LinkQuality(Some(230))));
        assert_eq!(answer(&mut d, 0x1405, &[0xFE]), Some(Detail::Rssi(Some(-2))));
        assert_eq!(answer(&mut d, 0x1407, &[1, 0, 0, 0xF0, 9, 9]), Some(Detail::Clock(Some(1))));
        assert_eq!(answer(&mut d, 0x1407, &[1, 0]), Some(Detail::Clock(None)));
        let map = Some([[0xFF; 9].as_slice(), &[0x7F]].concat().try_into().unwrap());
        assert_eq!(answer(&mut d, 0x1406, &[1; 1]), Some(Detail::Channels { adaptive: true, map: None }));
        let full = [&[0][..], &[0xFF; 10]].concat();
        assert_eq!(answer(&mut d, 0x1406, &full), Some(Detail::Channels { adaptive: false, map }));
        d.on_event(&Event::RemoteVersion { status: 0, handle: H, lmp: 12, company: 0x94, subversion: 1 });
        let version = Detail::Version { lmp: 12, company: 0x94, subversion: 1 };
        assert_eq!(d.next_output(), Some(Output::Told { handle: H, detail: version }));
    }

    #[test]
    fn the_channels_are_read_when_asked_for() {
        let mut d = details();
        d.read_channels(H);
        assert_eq!(opcodes(&mut d), [0x1406]);
        d.on_refused(&Command::Raw { opcode: 0x1406, params: vec![H as u8, 0] }, Some(1));
        while d.next_output().is_some() {}
        d.read_channels(H);
        assert_eq!(opcodes(&mut d), []);
    }

    #[test]
    fn a_command_the_controller_does_not_have_is_not_sent_again() {
        let mut d = details();
        let command = |opcode| Command::Raw { opcode, params: vec![H as u8, 0] };
        d.on_refused(&command(0x1401), Some(1));
        assert_eq!(d.next_output(), Some(Output::Missing { opcode: 0x1401, status: Some(1) }));
        assert_eq!(d.next_output(), Some(Output::Told { handle: H, detail: Detail::FailedContacts(None) }));
        // Refused this once
        d.on_refused(&command(0x1403), Some(0x0C));
        assert_eq!(d.next_output(), Some(Output::Told { handle: H, detail: Detail::LinkQuality(None) }));
        d.on_refused(&command(0x041D), None);
        assert_eq!(d.next_output(), Some(Output::Missing { opcode: 0x041D, status: None }));
        d.on_timeout(POLL);
        assert_eq!(opcodes(&mut d), []);
        // The next device: what was refused is tried once more, and not told
        // again. What was not answered is not.
        d.on_connected(Time::ZERO, H);
        d.on_timeout(POLL);
        assert_eq!(opcodes(&mut d), [0x0C36, 0x041B, 0x1406, 0x1405, 0x1401, 0x1403]);
        d.on_refused(&command(0x1401), Some(1));
        assert_eq!(d.next_output(), Some(Output::Told { handle: H, detail: Detail::FailedContacts(None) }));
        d.on_timeout(3 * POLL);
        d.on_timeout(5 * POLL);
        assert!(!opcodes(&mut d).contains(&0x1401));
    }

    #[test]
    fn no_sniff_mode_while_a_stream_plays() {
        let mut d = details();
        d.on_stream(H, false);
        assert_eq!(sent(&mut d), []);
        d.on_stream(H, true);
        d.on_stream(H, true);
        d.on_stream(H, false);
        let policy = |p| Command::Raw { opcode: 0x080D, params: vec![H as u8, 0, p, 0] };
        assert_eq!(sent(&mut d), [policy(1), policy(5)]);
    }

    #[test]
    fn a_link_the_device_opened_gets_its_packet_types_with_the_stream() {
        let types = [Command::Raw { opcode: 0x040F, params: vec![H as u8, 0, 0x18, 0xCC] }];
        let mut d = details();
        d.on_link_up(H, true);
        // The headphones hand over the central's role first
        d.on_role_changed(H);
        assert_eq!(sent(&mut d), []);
        d.on_playing(H);
        d.on_playing(H);
        assert_eq!(sent(&mut d), types, "once");
        d.on_role_changed(H);
        assert_eq!(sent(&mut d), types, "again for the new roles");
        // This side named them when it opened the link
        let mut d = details();
        d.on_playing(H);
        d.on_role_changed(H);
        assert_eq!(sent(&mut d), []);
    }

    #[test]
    fn the_clock_is_read_once_the_roles_are_settled() {
        let mut d = details();
        assert!(!d.want_clock(Time::ZERO, H, Role::Central));
        assert_eq!(opcodes(&mut d), [0x1407]);

        let mut d = details();
        assert!(d.want_clock(Time::ZERO, H, Role::Peripheral));
        assert!(!d.want_clock(Time::ZERO, H, Role::Peripheral));
        assert_eq!(opcodes(&mut d), []);
        d.on_role_changed(H);
        assert_eq!((opcodes(&mut d), d.next_timeout()), (vec![0x1407], None));

        // The device does not say, or does not want to
        let mut d = details();
        assert!(d.want_clock(Time::ZERO, H, Role::Peripheral));
        d.on_timeout(CENTRAL_TIMEOUT);
        assert_eq!(d.next_output(), Some(Output::Told { handle: H, detail: Detail::StaysCentral(None) }));
        assert_eq!(opcodes(&mut d), [0x1407]);
        d.on_role_refused(H, 0x21);
        assert_eq!(d.next_output(), None);
    }
}
