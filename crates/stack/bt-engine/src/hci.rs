//! The command side of HCI: bring-up, command flow control and the answer to
//! each command.
//!
//! The controller says with every answer how many commands it takes
//! (Num_HCI_Command_Packets); the rest wait here. A command whose answer
//! does not come is given up after [`COMMAND_TIMEOUT`], so that one the
//! controller ignores never blocks the others.

use std::collections::VecDeque;
use std::fmt;
use std::time::Duration;

use bt_proto::BdAddr;
use bt_proto::hci::iso::{HOST_FEATURE_CONNECTED_STREAMS, IsoCommand};
use bt_proto::hci::{Command, LeCommand, opcode, status};
use bt_proto::wire::Reader;

use crate::Time;
use crate::details::is_optional;

/// A controller answers within milliseconds; CSR adapters took up to 2 s for
/// a link policy command
const COMMAND_TIMEOUT: Duration = Duration::from_secs(5);
/// For a command nothing depends on ([`may_go_unanswered`])
pub const OPTIONAL_TIMEOUT: Duration = Duration::from_millis(1500);
/// HCI Reset is sent again after this: an adapter just plugged in may miss
/// the first
const RESET_RETRY: Duration = Duration::from_secs(1);
const RESET_TRIES: u32 = 5;
/// Commands in a row without an answer: the controller is gone
const MAX_UNANSWERED: u32 = 3;

/// Whether a command left unanswered says nothing about the controller: a
/// reading ([`is_optional`]), or a command of the chip maker's own (OGF 0x3F)
fn may_go_unanswered(opcode: u16) -> bool {
    is_optional(opcode) || opcode >> 10 == 0x3F
}

/// The events the stack reads: all of a BR/EDR controller's up to version
/// 2.0 (bits 0 to 44), Extended Inquiry Result, Encryption Key Refresh
/// Complete and the events of Secure Simple Pairing (46 to 53); no LE events
const EVENT_MASK: u64 = 0x003F_DFFF_FFFF_FFFF;
/// Those of a controller without Secure Simple Pairing: the mask every
/// controller starts with (Core Vol 4 Part E, 7.3.1)
const BASIC_EVENT_MASK: u64 = 0x0000_1FFF_FFFF_FFFF;

/// A number to show the user (58): only a stack that shows some asks for it
const PASSKEY_EVENT: u64 = 1 << 58;
/// With it, all events of LE
const LE_META_EVENT: u64 = 1 << 61;
/// Connections (0, 9), reports (1, 12), new parameters (2, 5), a device's
/// request for a key (4)
const LE_EVENT_MASK: u64 = 0x1237;
/// ... and with isochronous channels: a stream is up (24), a broadcast is up
/// or ended (26, 27)
const ISO_EVENT_MASK: u64 = LE_EVENT_MASK | 0x0D00_0000;

/// The last step: connectable, not discoverable
const PAGE_SCAN: Command = Command::WriteScanEnable { scans: 0x02 };
/// ... and discoverable
const ALL_SCANS: Command = Command::WriteScanEnable { scans: 0x03 };

/// Link policy settings (Core Vol 4 Part E, 7.2.12)
const POLICY_ROLE_SWITCH: u16 = 0x0001;
const POLICY_SNIFF: u16 = 0x0004;

/// What the controller said of itself during bring-up
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ControllerInfo {
    pub addr: Option<BdAddr>,
    pub hci_version: u8,
    /// Bluetooth SIG company ID of the chip's maker
    pub manufacturer: u16,
    pub lmp_subversion: u16,
    /// Supported HCI commands (Core Vol 4 Part E, 6.27)
    pub commands: Commands,
    /// Supported LMP features, page 0
    pub features: [u8; 8],
    /// Bytes of data an ACL packet may hold, and how many it buffers
    pub acl_len: u16,
    pub acl_packets: u16,
    /// The same of SCO packets; 0: it takes none
    pub sco_len: u8,
    pub sco_packets: u16,
    /// None: no LE, or not wanted ([`Setup::le`])
    pub le: Option<LeInfo>,
}

/// The LE side of the controller
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LeInfo {
    /// Supported LE features, page 0
    pub features: u64,
    /// Buffers for LE links; none: these use the others
    pub acl_len: u16,
    pub acl_packets: u16,
    /// Buffers for isochronous channels; none: it has no such channels
    pub iso_len: u16,
    pub iso_packets: u8,
}

/// The bits of Read Local Supported Commands
#[derive(Clone, PartialEq, Eq)]
pub struct Commands([u8; 64]);

impl Default for Commands {
    fn default() -> Commands {
        Commands([0; 64])
    }
}

/// 64 bytes say nothing in a log
impl fmt::Debug for Commands {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Commands({})", self.0.iter().map(|b| b.count_ones()).sum::<u32>())
    }
}

impl Commands {
    fn has(&self, octet: usize, bit: u8) -> bool {
        self.0[octet] >> bit & 1 == 1
    }

    /// Takes back commands the controller lists and cannot do (octet, bit)
    fn clear(&mut self, bits: &[(usize, u8)]) {
        for &(octet, bit) in bits {
            if let Some(o) = self.0.get_mut(octet) {
                *o &= !(1u8.checked_shl(bit.into()).unwrap_or(0));
            }
        }
    }

    /// Whether the controller lists a command; all, if it lists none
    pub fn lists(&self, octet: usize, bit: u8) -> bool {
        self.has(octet, bit) || self.0 == [0; 64]
    }

    /// Read Clock: the time base of a stream that follows the link's clock
    pub fn read_clock(&self) -> bool {
        self.lists(15, 7)
    }

    pub fn read_encryption_key_size(&self) -> bool {
        self.has(20, 4)
    }

    /// LE Set Extended Scan Parameters and Enable, LE Extended Create
    /// Connection: then the older ones are not used
    pub fn extended_advertising(&self) -> bool {
        (5..=7).all(|bit| self.has(37, bit))
    }

    fn secure_connections_host_support(&self) -> bool {
        self.has(32, 3)
    }

    /// LE Read Buffer Size v2: the isochronous channels of LE Audio
    pub fn isochronous_channels(&self) -> bool {
        self.has(41, 5)
    }

    /// LE Read ISO TX Sync
    pub fn iso_tx_sync(&self) -> bool {
        self.has(41, 6)
    }
}

/// Why the controller cannot be used (any more)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// Not one answer to HCI Reset
    NoAnswer,
    /// It answered, but bring-up failed
    Unusable(&'static str),
    StoppedAnswering,
    HardwareError,
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Fault::NoAnswer => "the controller does not answer HCI Reset",
            Fault::Unusable(why) => why,
            Fault::StoppedAnswering => "the controller stopped answering",
            Fault::HardwareError => "the controller reported a hardware error",
        })
    }
}

impl ControllerInfo {
    fn feature(&self, bit: usize) -> bool {
        self.features[bit / 8] >> (bit % 8) & 1 == 1
    }

    /// Packets can be marked non-flushable, so a flush timeout may be set
    /// for the audio alone
    pub fn non_flushable_packets(&self) -> bool {
        self.feature(54)
    }

    pub fn simple_pairing(&self) -> bool {
        self.feature(51)
    }

    /// eSCO links and data in the codec's own frames: what a voice link
    /// with another codec than CVSD takes
    pub fn wide_band_voice(&self) -> bool {
        self.features_unknown() || self.feature(31) && self.feature(19)
    }

    fn le(&self) -> bool {
        self.feature(38)
    }

    /// The controller did not say what it can do: everything is tried
    fn features_unknown(&self) -> bool {
        self.features == [0; 8]
    }

    fn may_pair_simply(&self) -> bool {
        self.features_unknown() || self.simple_pairing()
    }

    /// What links may do, as far as the controller can
    pub fn link_policy(&self) -> u16 {
        let allow = |bit, setting| if self.features_unknown() || self.feature(bit) { setting } else { 0 };
        allow(5, POLICY_ROLE_SWITCH) | allow(7, POLICY_SNIFF)
    }
}

/// How the controller is set up
#[derive(Debug, Clone)]
pub struct Setup {
    pub local_name: String,
    pub class_of_device: u32,
    pub page_timeout: Duration,
    /// The controller's LE side is used, if it has one
    pub le: bool,
    /// Secure Connections on BR/EDR links: only their keys give LE ones
    pub secure_connections: bool,
    /// Some devices pair with a number the user is shown
    pub passkeys: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Output {
    /// Bring-up is complete
    Ready,
    /// The controller cannot be used
    Failed(Fault),
    /// A command succeeded, or was started (Command Status, without
    /// parameters); what it answered after its status
    Answered(Command, Vec<u8>),
    /// A command failed, with the HCI status
    Refused(Command, u8),
    /// A command nothing depends on got no answer
    Unanswered(Command),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Off,
    Starting,
    Ready,
    Failed,
}

#[derive(Debug)]
struct Sent {
    command: Command,
    deadline: Time,
}

#[derive(Debug)]
pub struct Hci {
    setup: Setup,
    /// Commands the controller lists wrongly (octet, bit)
    broken: &'static [(usize, u8)],
    state: State,
    info: ControllerInfo,
    /// Commands the controller has no room for yet
    queue: VecDeque<Command>,
    /// Commands without an answer yet
    sent: Vec<Sent>,
    credits: u8,
    /// The controller took its last credit back while nothing is with it:
    /// until when it may take to give one
    starved: Option<Time>,
    resets: u32,
    unanswered: u32,
    out: VecDeque<Output>,
}

impl Hci {
    pub fn new(setup: Setup) -> Hci {
        Hci {
            setup,
            broken: &[],
            state: State::Off,
            info: ControllerInfo::default(),
            queue: VecDeque::new(),
            sent: Vec::new(),
            credits: 1,
            starved: None,
            resets: 0,
            unanswered: 0,
            out: VecDeque::new(),
        }
    }

    pub fn info(&self) -> &ControllerInfo {
        &self.info
    }

    pub fn is_ready(&self) -> bool {
        self.state == State::Ready
    }

    /// Commands (octet and bit of Read Local Supported Commands) this
    /// controller lists and answers wrongly: never sent to it
    pub fn set_broken_commands(&mut self, broken: &'static [(usize, u8)]) {
        self.broken = broken;
    }

    /// Begins bring-up with HCI Reset
    pub fn start(&mut self) {
        self.state = State::Starting;
        self.info = ControllerInfo::default();
        self.queue.clear();
        self.sent.clear();
        self.credits = 1;
        self.starved = None;
        self.resets = 1;
        self.unanswered = 0;
        self.queue.push_back(Command::Reset);
    }

    /// Whether devices find this PC
    pub fn set_discoverable(&mut self, on: bool) {
        self.send(if on { ALL_SCANS } else { PAGE_SCAN });
    }

    pub fn send(&mut self, command: Command) {
        if self.state != State::Failed {
            self.queue.push_back(command);
        }
    }

    /// The controller takes a command now. Bring-up goes step by step; what
    /// was asked for meanwhile waits.
    fn takes_command(&self) -> bool {
        self.credits > 0 && (self.state != State::Starting || self.sent.is_empty())
    }

    /// Whether [`Hci::next_command`] has one
    pub fn has_command(&self) -> bool {
        self.takes_command() && !self.queue.is_empty()
    }

    /// The next command, if the controller takes one
    pub fn next_command(&mut self, now: Time) -> Option<Vec<u8>> {
        if self.credits == 0 && self.sent.is_empty() && !self.queue.is_empty() {
            self.starved.get_or_insert(now + COMMAND_TIMEOUT);
        } else {
            self.starved = None;
        }
        if !self.takes_command() {
            return None;
        }
        let command = self.queue.pop_front()?;
        self.credits -= 1;
        let packet = command.encode();
        let wait = match command.opcode() {
            opcode::RESET => RESET_RETRY,
            op if may_go_unanswered(op) => OPTIONAL_TIMEOUT,
            _ => COMMAND_TIMEOUT,
        };
        self.sent.push(Sent { command, deadline: now + wait });
        Some(packet)
    }

    pub fn next_output(&mut self) -> Option<Output> {
        self.out.pop_front()
    }

    pub fn on_command_status(&mut self, opcode: u16, credits: u8, status: u8) {
        self.credits = credits;
        if let Some(command) = self.take_sent(opcode) {
            self.answered(command, status, &[]);
        }
    }

    pub fn on_command_complete(&mut self, opcode: u16, credits: u8, params: &[u8]) {
        self.credits = credits;
        if let Some(command) = self.take_sent(opcode) {
            // Every command used here answers with its status first
            let (status, rest) = params.split_first().map_or((status::SUCCESS, params), |(s, rest)| (*s, rest));
            self.answered(command, status, rest);
        }
    }

    fn take_sent(&mut self, opcode: u16) -> Option<Command> {
        let i = self.sent.iter().position(|s| s.command.opcode() == opcode)?;
        self.unanswered = 0;
        Some(self.sent.remove(i).command)
    }

    fn answered(&mut self, command: Command, status: u8, params: &[u8]) {
        if self.state == State::Starting {
            self.bring_up(&command, status, params);
        } else if status == status::SUCCESS {
            self.out.push_back(Output::Answered(command, params.to_vec()));
        } else {
            self.out.push_back(Output::Refused(command, status));
        }
    }

    /// The next step after `command`. Commands a controller does not know
    /// are skipped, except those the stack cannot do without.
    fn bring_up(&mut self, command: &Command, status: u8, params: &[u8]) {
        let ok = status == status::SUCCESS;
        let mut r = Reader::new(params);
        let next = match command {
            Command::Reset if !ok => return self.unusable("HCI Reset failed"),
            Command::Reset => Command::ReadLocalVersion,
            Command::ReadLocalVersion => {
                if ok && let (Ok(hci), Ok(_), Ok(_)) = (r.u8(), r.u16_le(), r.u8()) {
                    self.info.hci_version = hci;
                    self.info.manufacturer = r.u16_le().unwrap_or_default();
                    self.info.lmp_subversion = r.u16_le().unwrap_or_default();
                }
                Command::ReadLocalSupportedCommands
            }
            Command::ReadLocalSupportedCommands => {
                if ok && let Ok(commands) = r.array() {
                    self.info.commands = Commands(commands);
                    self.info.commands.clear(self.broken);
                }
                Command::ReadLocalSupportedFeatures
            }
            Command::ReadLocalSupportedFeatures => {
                if ok && let Ok(features) = r.array() {
                    self.info.features = features;
                }
                Command::ReadBdAddr
            }
            Command::ReadBdAddr => {
                let (true, Ok(addr)) = (ok, r.addr()) else {
                    return self.unusable("the controller has no address");
                };
                self.info.addr = Some(addr);
                Command::ReadBufferSize
            }
            Command::ReadBufferSize => {
                let (true, Ok(len), Ok(sco_len), Ok(packets)) = (ok, r.u16_le(), r.u8(), r.u16_le()) else {
                    return self.unusable("the controller does not tell its buffers");
                };
                // The least the specification allows is 27 bytes
                if len < 27 || packets == 0 {
                    return self.unusable("the controller has no ACL buffers");
                }
                self.info.acl_len = len;
                self.info.acl_packets = packets;
                self.info.sco_len = sco_len;
                self.info.sco_packets = r.u16_le().unwrap_or_default();
                Command::SetEventMask { mask: self.event_mask() }
            }
            // It takes none of the newer events: at least the basic ones
            Command::SetEventMask { mask } if !ok && *mask != BASIC_EVENT_MASK => {
                Command::SetEventMask { mask: BASIC_EVENT_MASK }
            }
            Command::SetEventMask { .. } if self.info.may_pair_simply() => Command::WriteSimplePairingMode { on: true },
            Command::SetEventMask { .. } => Command::WriteLocalName { name: self.setup.local_name.clone() },
            Command::WriteSimplePairingMode { .. } => Command::WriteLocalName { name: self.setup.local_name.clone() },
            Command::WriteLocalName { .. } => Command::WriteClassOfDevice { class: self.setup.class_of_device },
            Command::WriteClassOfDevice { .. } => {
                let slots = self.setup.page_timeout.as_micros() / 625;
                Command::WritePageTimeout { slots: slots.clamp(1, 0xFFFF) as u16 }
            }
            // Role switch and sniff mode allowed
            Command::WritePageTimeout { .. } if self.info.link_policy() != 0 => {
                Command::WriteDefaultLinkPolicySettings { settings: self.info.link_policy() }
            }
            Command::WritePageTimeout { .. } | Command::WriteDefaultLinkPolicySettings { .. } => {
                if self.setup.secure_connections && self.info.commands.secure_connections_host_support() {
                    Command::WriteSecureConnectionsHostSupport
                } else {
                    self.begin_le()
                }
            }
            Command::WriteSecureConnectionsHostSupport => self.begin_le(),
            Command::WriteLeHostSupport => {
                let mask = if self.info.commands.isochronous_channels() { ISO_EVENT_MASK } else { LE_EVENT_MASK };
                Command::Le(LeCommand::SetEventMask { mask })
            }
            Command::Le(LeCommand::SetEventMask { .. }) => Command::Le(LeCommand::ReadLocalFeatures),
            Command::Le(LeCommand::ReadLocalFeatures) => {
                let features = if ok { r.array().map_or(0, u64::from_le_bytes) } else { 0 };
                self.info.le = Some(LeInfo { features, ..LeInfo::default() });
                Command::Le(if self.info.commands.isochronous_channels() {
                    LeCommand::ReadBufferSizeV2
                } else {
                    LeCommand::ReadBufferSize
                })
            }
            Command::Le(LeCommand::ReadBufferSizeV2) if !ok => Command::Le(LeCommand::ReadBufferSize),
            Command::Le(LeCommand::ReadBufferSizeV2 | LeCommand::ReadBufferSize) => {
                if let (Some(le), Ok(len), Ok(packets)) = (&mut self.info.le, r.u16_le(), r.u8())
                    && len >= 27
                    && packets > 0
                {
                    (le.acl_len, le.acl_packets) = (len, packets.into());
                }
                if let (Some(le), Ok(len), Ok(packets)) = (&mut self.info.le, r.u16_le(), r.u8()) {
                    (le.iso_len, le.iso_packets) = (len, packets);
                }
                if self.info.le.as_ref().is_some_and(|le| le.iso_packets > 0) {
                    let bit = HOST_FEATURE_CONNECTED_STREAMS;
                    Command::Le(LeCommand::Iso(IsoCommand::SetHostFeature { bit }))
                } else {
                    PAGE_SCAN
                }
            }
            Command::Le(LeCommand::Iso(IsoCommand::SetHostFeature { .. })) => PAGE_SCAN,
            Command::WriteScanEnable { .. } => {
                self.state = State::Ready;
                self.out.push_back(Output::Ready);
                return;
            }
            _ => return,
        };
        // In front of commands queued meanwhile
        self.queue.push_front(next);
    }

    fn uses_le(&self) -> bool {
        self.setup.le && self.info.le()
    }

    fn event_mask(&self) -> u64 {
        let passkeys = if self.setup.passkeys { PASSKEY_EVENT } else { 0 };
        match (self.info.may_pair_simply(), self.uses_le()) {
            (true, true) => EVENT_MASK | passkeys | LE_META_EVENT,
            (true, false) => EVENT_MASK | passkeys,
            (false, _) => BASIC_EVENT_MASK,
        }
    }

    /// The LE side, or what comes after it
    fn begin_le(&self) -> Command {
        if self.uses_le() { Command::WriteLeHostSupport } else { PAGE_SCAN }
    }

    fn unusable(&mut self, why: &'static str) {
        self.fail(Fault::Unusable(why));
    }

    fn fail(&mut self, why: Fault) {
        if self.state != State::Failed {
            self.state = State::Failed;
            self.queue.clear();
            self.sent.clear();
            self.out.push_back(Output::Failed(why));
        }
    }

    pub fn next_timeout(&self) -> Option<Time> {
        self.sent.iter().map(|s| s.deadline).chain(self.starved).min()
    }

    pub fn on_timeout(&mut self, now: Time) {
        if self.starved.is_some_and(|t| t <= now) {
            // It does not count right: try
            self.starved = None;
            self.credits = 1;
        }
        while let Some(i) = self.sent.iter().position(|s| s.deadline <= now) {
            let command = self.sent.remove(i).command;
            self.credits = self.credits.max(1);
            if command == Command::Reset {
                if self.resets >= RESET_TRIES {
                    return self.fail(Fault::NoAnswer);
                }
                self.resets += 1;
                self.queue.push_front(Command::Reset);
                continue;
            }
            if may_go_unanswered(command.opcode()) {
                self.out.push_back(Output::Unanswered(command));
                continue;
            }
            self.unanswered += 1;
            if self.unanswered >= MAX_UNANSWERED {
                return self.fail(Fault::StoppedAnswering);
            }
            self.answered(command, status::UNKNOWN_COMMAND, &[]);
        }
    }

    /// A hardware error: the controller lost its state
    pub fn on_hardware_error(&mut self) {
        self.fail(Fault::HardwareError);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const T0: Time = Time::ZERO;

    pub(crate) fn setup() -> Setup {
        Setup {
            local_name: "PC".into(),
            class_of_device: 0x200428,
            page_timeout: Duration::from_millis(20_480),
            le: true,
            secure_connections: true,
            passkeys: false,
        }
    }

    /// A controller's answer parameters (status first) for bring-up
    pub(crate) fn answer(opcode: u16) -> Vec<u8> {
        match opcode {
            0x1001 => vec![0, 9, 1, 0, 9, 0x5D, 0, 0x61, 0x87],
            // Read Encryption Key Size, no isochronous channels
            0x1002 => [&[0][..], &[0; 20], &[0x10], &[0; 43]].concat(),
            // Role switch, sniff mode; simple pairing, non-flushable packets
            0x1003 => vec![0, 0xA0, 0, 0, 0, 0, 0, 0x48, 0],
            0x1408 => vec![0, 0x0B, 0, 16],
            0x1009 => vec![0, 1, 0, 0, 0xD0, 0xA2, 0],
            0x1005 => vec![0, 0xFD, 0x03, 0, 8, 0, 0, 0],
            _ => vec![0],
        }
    }

    fn opcode(p: &[u8]) -> u16 {
        u16::from_le_bytes([p[0], p[1]])
    }

    #[test]
    fn bring_up_reads_and_writes_everything_in_turn() {
        let mut h = Hci::new(setup());
        h.start();
        let mut seen = Vec::new();
        while let Some(p) = h.next_command(T0) {
            // One command at a time
            assert_eq!(h.next_command(T0), None);
            seen.push(opcode(&p));
            h.on_command_complete(opcode(&p), 1, &answer(opcode(&p)));
        }
        assert_eq!(
            seen,
            [0x0C03, 0x1001, 0x1002, 0x1003, 0x1009, 0x1005, 0x0C01, 0x0C56, 0x0C13, 0x0C24, 0x0C18, 0x080F, 0x0C1A]
        );
        assert_eq!(h.next_output(), Some(Output::Ready));
        let i = h.info();
        assert_eq!((i.acl_len, i.acl_packets, i.manufacturer, i.lmp_subversion), (1021, 8, 0x5D, 0x8761));
        assert!(i.non_flushable_packets() && i.simple_pairing());
        assert!(i.commands.read_encryption_key_size() && !i.commands.isochronous_channels());
        assert_eq!(h.next_timeout(), None);
    }

    /// As [`answer`], from a controller with LE: Secure Connections,
    /// isochronous channels
    pub(crate) fn le_answer(opcode: u16) -> Vec<u8> {
        match opcode {
            0x1002 => {
                let mut commands = answer(0x1002);
                commands[1 + 32] = 0x08;
                commands[1 + 41] = 0x20;
                commands
            }
            0x1003 => vec![0, 0xA0, 0, 0, 0, 0x40, 0, 0x48, 0],
            0x2003 => vec![0, 1, 0, 0, 0x10, 0, 0, 0, 0],
            0x2002 => vec![0, 251, 0, 4],
            0x2060 => vec![0, 251, 0, 4, 0x78, 0, 6],
            op => answer(op),
        }
    }

    #[test]
    fn the_le_side_is_set_up_if_there_is_one_and_it_is_wanted() {
        let mut h = Hci::new(setup());
        let sent = bring_up_with(&mut h, |p| le_answer(opcode(p)));
        assert_eq!(sent_of(&sent, 0x0C01), [[0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xDF, 0x3F, 0x20]]);
        let opcodes: Vec<_> = sent[12..].iter().map(|p| opcode(p)).collect();
        assert_eq!(opcodes, [0x0C7A, 0x0C6D, 0x2001, 0x2003, 0x2060, 0x2074, 0x0C1A]);
        assert_eq!(sent_of(&sent, 0x0C6D), [[1, 0]]);
        let info = LeInfo { features: 0x1000_0001, acl_len: 251, acl_packets: 4, iso_len: 120, iso_packets: 6 };
        assert_eq!(h.info().le, Some(info.clone()));
        // It lists the newer reading and does not have it; it shares its
        // buffers
        let odd = |p: &[u8]| match opcode(p) {
            0x2060 => vec![1],
            0x2002 => vec![0, 0, 0, 0],
            op => le_answer(op),
        };
        bring_up_with(&mut h, odd);
        assert_eq!(h.info().le, Some(LeInfo { features: info.features, ..LeInfo::default() }));
        let mut h = Hci::new(Setup { le: false, secure_connections: false, ..setup() });
        let sent = bring_up_with(&mut h, |p| le_answer(opcode(p)));
        assert_eq!((sent.len(), sent_of(&sent, 0x0C01)[0][7], h.info().le.clone()), (13, 0, None));
        let mut h = Hci::new(Setup { passkeys: true, ..setup() });
        assert_eq!(sent_of(&bring_up_with(&mut h, |p| le_answer(opcode(p))), 0x0C01)[0][7], 0x24);
    }

    #[test]
    fn what_is_asked_for_during_bring_up_comes_after_it() {
        let mut h = Hci::new(setup());
        h.start();
        h.send(Command::Disconnect { handle: 1, reason: 0x13 });
        let mut seen = Vec::new();
        while let Some(p) = h.next_command(T0) {
            // Room for more, and still one at a time
            assert_eq!(h.next_command(T0), None);
            seen.push(opcode(&p));
            h.on_command_complete(opcode(&p), 5, &answer(opcode(&p)));
        }
        assert_eq!((seen.len(), seen.last()), (14, Some(&0x0406)));
    }

    #[test]
    fn unknown_commands_are_skipped_but_not_the_needed_ones() {
        for (refused, works) in [(0x0C56, true), (0x1003, true), (0x080F, true), (0x1005, false), (0x1009, false)] {
            let mut h = Hci::new(setup());
            h.start();
            while let Some(p) = h.next_command(T0) {
                let op = opcode(&p);
                h.on_command_complete(op, 1, &if op == refused { vec![1] } else { answer(op) });
            }
            assert_eq!(h.next_output() == Some(Output::Ready), works, "0x{refused:04X}");
        }
    }

    /// The commands of a bring-up with these answers
    fn bring_up_with(h: &mut Hci, answers: impl Fn(&[u8]) -> Vec<u8>) -> Vec<Vec<u8>> {
        h.start();
        let mut sent = Vec::new();
        while let Some(p) = h.next_command(T0) {
            h.on_command_complete(opcode(&p), 1, &answers(&p));
            sent.push(p);
        }
        assert_eq!(h.next_output(), Some(Output::Ready));
        sent
    }

    fn sent_of(sent: &[Vec<u8>], op: u16) -> Vec<&[u8]> {
        sent.iter().filter(|p| opcode(p) == op).map(|p| &p[3..]).collect()
    }

    #[test]
    fn an_old_controller_is_not_asked_for_what_it_cannot_do() {
        let mut h = Hci::new(setup());
        // Role switch only
        let old = |p: &[u8]| if opcode(p) == 0x1003 { vec![0, 0x20, 0, 0, 0, 0, 0, 0, 0] } else { answer(opcode(p)) };
        let sent = bring_up_with(&mut h, old);
        assert_eq!(sent_of(&sent, 0x0C01), [[0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x1F, 0, 0]]);
        assert!(sent_of(&sent, 0x0C56).is_empty());
        assert_eq!(sent_of(&sent, 0x080F), [[1, 0]]);
        assert!(!h.info().simple_pairing() && !h.info().non_flushable_packets());
        // Neither: no policy to write
        let bare = |p: &[u8]| if opcode(p) == 0x1003 { vec![0, 1, 0, 0, 0, 0, 0, 0, 0] } else { answer(opcode(p)) };
        assert!(sent_of(&bring_up_with(&mut h, bare), 0x080F).is_empty());
        // It does not say: all is tried
        let silent = |p: &[u8]| if opcode(p) == 0x1003 { vec![1] } else { answer(opcode(p)) };
        assert_eq!(bring_up_with(&mut h, silent).len(), 13);
    }

    #[test]
    fn a_refused_event_mask_is_followed_by_the_basic_one() {
        let mut h = Hci::new(setup());
        let sent = bring_up_with(&mut h, |p| match opcode(p) {
            0x0C01 => vec![0x12],
            op => answer(op),
        });
        assert_eq!(sent_of(&sent, 0x0C01).iter().map(|p| p[6]).collect::<Vec<_>>(), [0x3F, 0]);
    }

    #[test]
    fn a_command_listed_wrongly_counts_as_missing() {
        let mut h = Hci::new(setup());
        h.set_broken_commands(&[(18, 3), (20, 4), (200, 9)]);
        bring_up_with(&mut h, |p| answer(opcode(p)));
        assert!(!h.info().commands.read_encryption_key_size());
    }

    #[test]
    fn a_controller_that_gives_no_credit_back_is_tried_again() {
        let mut h = Hci::new(setup());
        h.start();
        assert!(h.next_command(T0).is_some());
        h.on_command_complete(0x0C03, 0, &[0]);
        assert_eq!(h.next_command(T0), None);
        assert!(!h.has_command());
        assert_eq!(h.next_timeout(), Some(COMMAND_TIMEOUT));
        h.on_timeout(COMMAND_TIMEOUT);
        assert!(h.has_command());
        assert_eq!(opcode(&h.next_command(COMMAND_TIMEOUT).unwrap()), 0x1001);
    }

    #[test]
    fn reset_is_repeated_then_given_up() {
        let mut h = Hci::new(setup());
        h.start();
        let mut now = T0;
        for _ in 0..RESET_TRIES {
            assert_eq!(h.next_command(now), Some(vec![0x03, 0x0C, 0]));
            now = h.next_timeout().unwrap();
            h.on_timeout(now);
        }
        assert_eq!(h.next_command(now), None);
        assert_eq!(h.next_output(), Some(Output::Failed(Fault::NoAnswer)));
        // Nothing is sent to it any more
        h.send(Command::ReadBdAddr);
        assert_eq!(h.next_command(now), None);
    }

    #[test]
    fn a_reading_or_chip_command_without_an_answer_holds_nothing_up() {
        let mut h = ready();
        let read = Command::Raw { opcode: 0x041D, params: vec![1, 0] };
        let chip = Command::Raw { opcode: 0xFD98, params: vec![0x56, 1] };
        for read in [read, chip].iter().cycle().take(2 * MAX_UNANSWERED as usize) {
            h.send(read.clone());
            h.send(Command::ReadBdAddr);
            assert!(h.next_command(T0).is_some() && h.next_command(T0).is_none());
            h.on_timeout(OPTIONAL_TIMEOUT);
            assert_eq!(h.next_output(), Some(Output::Unanswered(read.clone())));
            assert_eq!(h.next_command(T0), Some(vec![0x09, 0x10, 0]));
            h.on_command_complete(0x1009, 1, &answer(0x1009));
            assert!(matches!(h.next_output(), Some(Output::Answered(Command::ReadBdAddr, _))));
        }
    }

    pub(crate) fn ready() -> Hci {
        let mut h = Hci::new(setup());
        h.start();
        while let Some(p) = h.next_command(T0) {
            h.on_command_complete(opcode(&p), 1, &answer(opcode(&p)));
        }
        assert_eq!(h.next_output(), Some(Output::Ready));
        h
    }

    #[test]
    fn commands_wait_for_credits() {
        let mut h = ready();
        let commands = [
            Command::Disconnect { handle: 1, reason: 0x13 },
            Command::Disconnect { handle: 2, reason: 0x13 },
            Command::ReadBdAddr,
        ];
        for c in &commands {
            h.send(c.clone());
        }
        assert!(h.next_command(T0).is_some());
        assert_eq!(h.next_command(T0), None);
        // No room yet, then for two
        h.on_command_status(0x0406, 0, 0);
        assert_eq!(h.next_command(T0), None);
        h.on_command_complete(0x0000, 2, &[]);
        assert!(h.next_command(T0).is_some());
        assert!(h.next_command(T0).is_some());
        h.on_command_status(0x0406, 1, 2);
        assert_eq!(h.next_output(), Some(Output::Answered(commands[0].clone(), vec![])));
        assert_eq!(h.next_output(), Some(Output::Refused(commands[1].clone(), 2)));
    }

    #[test]
    fn an_ignored_command_does_not_block_the_next_but_three_end_it() {
        let mut h = ready();
        for _ in 0..4 {
            h.send(Command::ReadBdAddr);
        }
        assert!(h.next_command(T0).is_some());
        let mut now = COMMAND_TIMEOUT;
        h.on_timeout(now);
        assert_eq!(h.next_output(), Some(Output::Refused(Command::ReadBdAddr, 1)));
        for _ in 0..2 {
            assert!(h.next_command(now).is_some());
            now += COMMAND_TIMEOUT;
            h.on_timeout(now);
        }
        assert!(matches!(h.next_output(), Some(Output::Refused(..))));
        assert!(matches!(h.next_output(), Some(Output::Failed(_))));
    }
}
