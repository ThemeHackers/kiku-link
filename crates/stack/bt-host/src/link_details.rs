//! Link details of each ACL link: the remote device's chip (version and
//! features), role and mode as the controller reports them, and the
//! readings polled with RSSI. The A2DP link's go to [`LinkStats::link`].
//!
//! Commands go out one at a time when the controller takes one, never more
//! than one of each per radio reading. One the controller does not list in
//! its supported commands is never sent; one it refuses as unknown is not
//! sent again until HCI starts over.
//!
//! A command left without any answer would hold BTstack's command slot for
//! good (BTstack has no command timeout once HCI is up): RSSI, AFH and every
//! later command would stop. A controller can list a command and still never
//! answer it (one did so with Read Remote Version). After [`COMMAND_TIMEOUT`]
//! with no Command Complete / Status of any kind, [`LinkTracker::overdue`]
//! counts the command as unsupported for this HCI session and the app frees
//! the slot (see `HostApp::link_command_timeout`).

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use btstack_sys::Stack;
use btstack_sys::consts::*;

use crate::events::{addr_at, addr_str, le16, u8_at};
use crate::stats::{LinkDetails, LinkMode, LinkStats, RemoteFeatures, RemoteVersion};

/// Unknown HCI Command / Unsupported Feature or Parameter Value: the
/// controller does not have it
const ERROR_CODE_UNKNOWN_HCI_COMMAND: u8 = 0x01;
const ERROR_CODE_UNSUPPORTED_FEATURE_OR_PARAMETER_VALUE: u8 = 0x11;

/// How long one of our commands may go without a Command Complete / Status.
/// Controllers answer these within milliseconds (Read Remote Version with
/// its Command Status, the event comes later); well below the 2 s of the
/// liveness probe that waits behind it.
pub(crate) const COMMAND_TIMEOUT: Duration = Duration::from_millis(1500);

/// How long the piconet clock reading waits for a role switch to central
/// to be answered. A switch takes a few connection events; the core waits
/// 1.5 s for the reading once the stream is set up.
pub(crate) const CENTRAL_WAIT: Duration = Duration::from_millis(1000);

/// The poll interval a stream asks for ([`LinkRead::ShortPoll`]), in µs, and
/// the token rate that goes with it, in bytes/s. An RTL8761BU refuses both a
/// shorter one and a stream's real rate (0x2D, QoS Rejected).
const SHORT_POLL_US: u32 = 7500;
const SHORT_POLL_TOKEN_RATE: u32 = 20_000;

/// HCI event: QoS Setup Complete
const HCI_EVENT_QOS_SETUP_COMPLETE: u8 = 0x0D;

/// A reading of a link, or a setting given to it again
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LinkRead {
    /// Read Clock (the piconet clock): a source-timed aptX Adaptive stream
    PiconetClock,
    FailedContacts,
    LinkQuality,
    RemoteVersion,
    SupervisionTimeout,
    /// Change Connection Packet Type with every type BTstack asks for at
    /// set-up, after a voice link (eSCO) ended: a controller can stay on
    /// slower packets afterwards (issue #86, A2DP at under half its rate
    /// after some eSCO links, the next eSCO link fixing it again). Also once
    /// a stream starts on a link the device opened: only Create Connection
    /// names packet types, accepting a connection does not
    /// ([`Acl::types_due`])
    PacketTypes,
    /// Write Link Policy Settings without sniff, while a stream runs and
    /// from a voice link's end until the stream runs again. Earbuds ask
    /// for sniff about 0.4 s after a stream that was closed and opened
    /// again on the same link (a codec change) has started: the link then
    /// carried nothing for up to a sniff interval (0.5 s) and the audio of
    /// that time was dropped. Headphones that take 2 s to accept the
    /// stream after a voice link can change their sniff mode twice in that
    /// wait, and a controller stopped sending right after (issue #86)
    SniffOff,
    /// Sniff allowed again, as at connection set-up: the stream stopped,
    /// or a voice link is up
    SniffOn,
    /// QoS Setup with a short latency, once a stream starts. A central
    /// polls an idle link every 40 slots (25 ms) unless asked for less, and
    /// an RTL8761BU sends nothing before that poll, also when audio came in
    /// meanwhile: each time its queue ran dry the next packet waited about
    /// 21 ms with the air free
    ShortPoll,
}

impl LinkRead {
    const ALL: [LinkRead; 9] = [
        LinkRead::PiconetClock,
        LinkRead::FailedContacts,
        LinkRead::LinkQuality,
        LinkRead::RemoteVersion,
        LinkRead::SupervisionTimeout,
        LinkRead::PacketTypes,
        LinkRead::SniffOff,
        LinkRead::SniffOn,
        LinkRead::ShortPoll,
    ];

    fn opcode(self) -> u16 {
        match self {
            LinkRead::PiconetClock => HCI_OPCODE_READ_CLOCK,
            LinkRead::FailedContacts => HCI_OPCODE_READ_FAILED_CONTACT_COUNTER,
            LinkRead::LinkQuality => HCI_OPCODE_READ_LINK_QUALITY,
            LinkRead::RemoteVersion => HCI_OPCODE_READ_REMOTE_VERSION_INFORMATION,
            LinkRead::SupervisionTimeout => HCI_OPCODE_READ_LINK_SUPERVISION_TIMEOUT,
            LinkRead::PacketTypes => HCI_OPCODE_CHANGE_CONNECTION_PACKET_TYPE,
            LinkRead::SniffOff | LinkRead::SniffOn => HCI_OPCODE_WRITE_LINK_POLICY_SETTINGS,
            LinkRead::ShortPoll => HCI_OPCODE_QOS_SETUP,
        }
    }

    /// Its bit in Read Local Supported Commands: (octet, bit)
    fn supported_bit(self) -> (usize, u8) {
        match self {
            LinkRead::PiconetClock => (15, 7),
            LinkRead::FailedContacts => (15, 2),
            LinkRead::LinkQuality => (15, 4),
            LinkRead::RemoteVersion => (2, 7),
            LinkRead::SupervisionTimeout => (11, 0),
            LinkRead::PacketTypes => (1, 6),
            LinkRead::SniffOff | LinkRead::SniffOn => (5, 2),
            LinkRead::ShortPoll => (4, 6),
        }
    }

    fn send(self, stack: &Stack, handle: u16) -> u8 {
        match self {
            LinkRead::PiconetClock => stack.cmd_read_clock(handle),
            LinkRead::FailedContacts => stack.cmd_read_failed_contact_counter(handle),
            LinkRead::LinkQuality => stack.cmd_read_link_quality(handle),
            LinkRead::RemoteVersion => stack.cmd_read_remote_version(handle),
            LinkRead::SupervisionTimeout => stack.cmd_read_link_supervision_timeout(handle),
            LinkRead::PacketTypes => stack.cmd_restore_acl_packet_types(handle),
            LinkRead::SniffOff => stack.cmd_allow_sniff(handle, false),
            LinkRead::SniffOn => stack.cmd_allow_sniff(handle, true),
            LinkRead::ShortPoll => stack.cmd_qos_setup(handle, SHORT_POLL_TOKEN_RATE, SHORT_POLL_US),
        }
    }
}

#[derive(Debug, Clone)]
struct Acl {
    addr: [u8; 6],
    d: LinkDetails,
    /// The last Failed Contact Counter reading and when
    fcc_last: Option<(u16, Instant)>,
    /// Sniff is refused for now ([`LinkRead::SniffOff`])
    sniff_off: bool,
    /// The piconet clock is read with each poll
    /// ([`LinkTracker::piconet_clock_wanted`])
    clock_wanted: bool,
    /// Switch Role to central asked for and not answered yet: the piconet
    /// clock is read once it is (see [`LinkTracker::piconet_clock_wanted`])
    central_asked: Option<Instant>,
    /// Switch Role was asked for on this link already (once per link)
    central_tried: bool,
    /// The device opened the link, and the controller was not told its
    /// packet types since (or since the roles were switched): they go out
    /// with the next stream start. A Barrot adapter carried 82 packets/s on
    /// each such link and 187 on those the PC opened (issue #1298)
    types_due: bool,
    /// An LE link: only its remote version is read. A dual-mode device has
    /// the same address on its classic link, which address lookups mean.
    le: bool,
}

#[derive(Debug, Default)]
pub(crate) struct LinkTracker {
    links: HashMap<u16, Acl>,
    reads: VecDeque<(LinkRead, u16)>,
    /// Opcodes the controller refused as unknown (or never answered) in this
    /// HCI session
    refused: Vec<u16>,
    /// Our command sent last and when, until any Command Complete / Status
    in_flight: Option<(u16, Instant)>,
    /// The controller's supported commands (Read Local Supported Commands
    /// during HCI init); None: not read, everything is tried
    supported: Option<[u8; 64]>,
}

/// Rises of a Failed Contact Counter from `prev` to `now`: it counts packets
/// given up on in a row and starts over at 0 when one gets through, so a
/// lower reading is a restart and counts as `now` new ones
pub(crate) fn failed_contact_rises(prev: u16, now: u16) -> u64 {
    if now >= prev { u64::from(now - prev) } else { u64::from(now) }
}

pub use media_queue::stats::best_packet;

impl LinkTracker {
    /// HCI starts (again): commands refused before may work with another
    /// controller
    pub fn reset(&mut self) {
        // Read during the init that just ended
        let supported = self.supported.take();
        *self = LinkTracker { supported, ..Default::default() };
    }

    fn listed(&self, read: LinkRead) -> bool {
        let (octet, bit) = read.supported_bit();
        self.supported.is_none_or(|s| s[octet] & (1 << bit) != 0)
    }

    /// A link came up (Connection Complete, success), opened by the device
    /// or by this PC
    pub fn connected(&mut self, stack: &Stack, handle: u16, addr: [u8; 6], by_device: bool) {
        let d = LinkDetails {
            central: stack.acl_role_central(handle),
            by_device: Some(by_device),
            mode: Some(LinkMode::Active),
            ..Default::default()
        };
        self.links.insert(
            handle,
            Acl {
                addr,
                d,
                fcc_last: None,
                sniff_off: false,
                clock_wanted: false,
                central_asked: None,
                central_tried: false,
                types_due: by_device,
                le: false,
            },
        );
    }

    /// An LE link came up: its remote controller's version is read (LE
    /// Audio takes Qualcomm headsets apart, issue #799; LeCore keeps the
    /// answer)
    pub fn le_connected(&mut self, handle: u16, addr: [u8; 6]) {
        let d = LinkDetails::default();
        self.links.insert(
            handle,
            Acl {
                addr,
                d,
                fcc_last: None,
                sniff_off: false,
                clock_wanted: false,
                central_asked: None,
                central_tried: false,
                types_due: false,
                le: true,
            },
        );
        self.queue(LinkRead::RemoteVersion, handle);
    }

    pub fn disconnected(&mut self, handle: u16) {
        self.links.remove(&handle);
        self.reads.retain(|&(_, h)| h != handle);
    }

    /// A voice link (SCO/eSCO) on the ACL link `handle` ended: its packet
    /// types are set again, and with a stream to `resume` on it, sniff is
    /// refused already while that starts
    pub fn voice_link_ended(&mut self, handle: u16, resume: bool) {
        if self.links.contains_key(&handle) {
            self.queue(LinkRead::PacketTypes, handle);
            if resume {
                self.allow_sniff(handle, false);
            }
        }
    }

    /// A voice link to `addr` is up: sniff as the headphones like it
    pub fn voice_link_started(&mut self, addr: [u8; 6]) {
        if let Some(handle) = self.links.iter().find(|(_, acl)| acl.addr == addr && !acl.le).map(|(&h, _)| h) {
            self.allow_sniff(handle, true);
        }
    }

    /// Classic HID link: keep sniff off so mouse/keyboard input stays responsive
    pub fn hid_connected(&mut self, handle: u16) {
        self.allow_sniff(handle, false);
    }

    fn allow_sniff(&mut self, handle: u16, allow: bool) {
        let Some(acl) = self.links.get(&handle) else { return };
        if acl.sniff_off != allow {
            return;
        }
        let (now, other) =
            if allow { (LinkRead::SniffOn, LinkRead::SniffOff) } else { (LinkRead::SniffOff, LinkRead::SniffOn) };
        // One still waiting for the other way never went out
        let before = self.reads.len();
        self.reads.retain(|&r| r != (other, handle));
        if self.reads.len() == before {
            self.queue(now, handle);
            if !self.reads.contains(&(now, handle)) {
                // The controller does not have the command
                return;
            }
        }
        if let Some(acl) = self.links.get_mut(&handle) {
            acl.sniff_off = !allow;
        }
    }

    /// The A2DP signaling channel is up on `handle`: what is read once per
    /// link
    pub fn a2dp_opened(&mut self, stack: &Stack, handle: u16) {
        let Some(acl) = self.links.get_mut(&handle) else { return };
        acl.d.encryption_key_size = stack.acl_encryption_key_size(handle);
        if acl.d.central.is_none() {
            acl.d.central = stack.acl_role_central(handle);
        }
        let version = acl.d.remote_version.is_none();
        let features = acl.d.remote_features.is_none();
        if version {
            self.queue(LinkRead::RemoteVersion, handle);
        }
        self.queue(LinkRead::SupervisionTimeout, handle);
        if features {
            stack.remote_features_query(handle);
        }
    }

    /// The stream started: the per-stream counts start over, sniff is
    /// refused while it runs ([`LinkRead::SniffOff`]), and a link the device
    /// opened gets its packet types ([`Acl::types_due`])
    pub fn stream_started(&mut self, handle: Option<u16>) {
        if let Some(acl) = handle.and_then(|h| self.links.get_mut(&h)) {
            acl.d.role_changes = 0;
            acl.d.sniff_entries = 0;
            acl.d.failed_contacts_stream = 0;
        }
        if let Some(h) = handle {
            self.allow_sniff(h, false);
            self.give_packet_types(h);
        }
    }

    fn give_packet_types(&mut self, handle: u16) {
        if self.links.get_mut(&handle).is_some_and(|acl| std::mem::take(&mut acl.types_due)) {
            self.queue(LinkRead::PacketTypes, handle);
        }
    }

    /// The stream that started runs on a controller that leaves an idle link
    /// alone until its next poll ([`LinkRead::ShortPoll`]). Only the central
    /// sets the poll interval.
    pub fn short_poll(&mut self, handle: Option<u16>) {
        if let Some(h) = handle.filter(|h| self.links.get(h).is_some_and(|acl| acl.d.central != Some(false))) {
            self.queue(LinkRead::ShortPoll, h);
        }
    }

    /// The stream stopped (suspended, closed, or its link is going down):
    /// sniff as the headphones like it
    pub fn stream_stopped(&mut self, handle: Option<u16>) {
        if let Some(h) = handle {
            self.allow_sniff(h, true);
        }
    }

    /// With each RSSI reading of the A2DP link: the polled readings, and the
    /// key size if BTstack did not have it before
    pub fn poll(&mut self, stack: &Stack, handle: u16) {
        if let Some(acl) = self.links.get_mut(&handle)
            && acl.d.encryption_key_size.is_none()
        {
            acl.d.encryption_key_size = stack.acl_encryption_key_size(handle);
        }
        self.queue(LinkRead::FailedContacts, handle);
        self.queue(LinkRead::LinkQuality, handle);
        // Read again: the PC's clock and the controller's drift apart
        if self.links.get(&handle).is_some_and(|acl| acl.clock_wanted && acl.central_asked.is_none()) {
            self.queue(LinkRead::PiconetClock, handle);
        }
    }

    /// The link `handle` may carry a source-timed stream (its sink offers
    /// aptX Adaptive): its piconet clock is read now and with each poll
    ///
    /// True when the caller is to ask for a role switch to central first
    /// ([`Stack::request_central`]): we are the link's peripheral, as when
    /// the headphones connected to the PC. MOMENTUM True Wireless 5 then
    /// played nothing of a source-timed stream, and played it once the PC
    /// had opened the link itself (issue #671). The clock is read once the
    /// switch is answered ([`CENTRAL_WAIT`] at most): a reading from before
    /// it is of the other device's piconet.
    pub fn piconet_clock_wanted(&mut self, handle: u16) -> bool {
        let Some(acl) = self.links.get_mut(&handle) else { return false };
        acl.clock_wanted = true;
        if acl.d.central == Some(false) && !acl.central_tried {
            acl.central_tried = true;
            acl.central_asked = Some(Instant::now());
            return true;
        }
        if acl.central_asked.is_none() {
            self.queue(LinkRead::PiconetClock, handle);
        }
        false
    }

    /// The role switch asked for on `handle` was answered (or could not
    /// be sent): the clock is read now
    pub fn central_answered(&mut self, handle: u16) {
        let Some(acl) = self.links.get_mut(&handle) else { return };
        if acl.central_asked.take().is_some() && acl.clock_wanted && acl.d.piconet_clock.is_none() {
            self.queue(LinkRead::PiconetClock, handle);
        }
    }

    /// A role switch still unanswered after [`CENTRAL_WAIT`]: the clock is
    /// read on the link as it is
    pub fn central_overdue(&mut self, now: Instant) {
        let late: Vec<u16> = self
            .links
            .iter()
            .filter(|(_, a)| a.central_asked.is_some_and(|at| now.saturating_duration_since(at) >= CENTRAL_WAIT))
            .map(|(&h, _)| h)
            .collect();
        for handle in late {
            tracing::info!("role switch to central: no answer within {} ms", CENTRAL_WAIT.as_millis());
            self.central_answered(handle);
        }
    }

    /// The controller cannot be asked for the piconet clock
    fn piconet_clock_unavailable(&self) -> bool {
        !self.listed(LinkRead::PiconetClock) || self.refused.contains(&HCI_OPCODE_READ_CLOCK)
    }

    fn queue(&mut self, read: LinkRead, handle: u16) {
        if self.listed(read) && !self.refused.contains(&read.opcode()) && !self.reads.contains(&(read, handle)) {
            self.reads.push_back((read, handle));
        }
    }

    /// Sends the next reading if the controller takes a command now (after
    /// each Command Complete / Status, and after queueing); true when one
    /// went out (its answer is due within [`COMMAND_TIMEOUT`])
    pub fn send_next(&mut self, stack: &Stack) -> bool {
        while let Some(&(read, handle)) = self.reads.front() {
            if !self.links.contains_key(&handle) {
                self.reads.pop_front();
                continue;
            }
            if !stack.can_send_command_now() {
                return false;
            }
            self.reads.pop_front();
            let status = read.send(stack, handle);
            if status == ERROR_CODE_SUCCESS {
                self.in_flight = Some((read.opcode(), Instant::now()));
                return true;
            }
            tracing::debug!("link details: {read:?} not sent (0x{status:02X})");
        }
        false
    }

    /// Our command still without any answer at `now`, [`COMMAND_TIMEOUT`]
    /// after it went out: counted as unsupported for this HCI session (not
    /// sent again until HCI starts over), its opcode returned once
    pub fn overdue(&mut self, now: Instant) -> Option<u16> {
        let (opcode, at) = self.in_flight?;
        if now.saturating_duration_since(at) < COMMAND_TIMEOUT {
            return None;
        }
        self.in_flight = None;
        tracing::warn!(
            "link details: no answer to command 0x{opcode:04X} in {} ms, not sent again",
            COMMAND_TIMEOUT.as_millis()
        );
        if !self.refused.contains(&opcode) {
            self.refused.push(opcode);
        }
        self.reads.retain(|&(r, _)| r.opcode() != opcode);
        Some(opcode)
    }

    /// How long our command still has before [`overdue`](Self::overdue)
    /// counts it: the run loop timer can fire a little before `Instant`
    /// says the time is up
    pub fn due_in(&self, now: Instant) -> Option<Duration> {
        let (_, at) = self.in_flight?;
        COMMAND_TIMEOUT.checked_sub(now.saturating_duration_since(at)).filter(|d| !d.is_zero())
    }

    /// A command the controller did not take: unknown ones are not sent
    /// again
    fn refused(&mut self, opcode: u16, status: u8) {
        if matches!(status, ERROR_CODE_UNKNOWN_HCI_COMMAND | ERROR_CODE_UNSUPPORTED_FEATURE_OR_PARAMETER_VALUE)
            && !self.refused.contains(&opcode)
        {
            tracing::info!("link details: the controller does not support command 0x{opcode:04X} (0x{status:02X})");
            self.refused.push(opcode);
            self.reads.retain(|&(r, _)| r.opcode() != opcode);
        }
    }

    fn ours(opcode: u16) -> bool {
        LinkRead::ALL.iter().any(|r| r.opcode() == opcode)
    }

    /// An HCI event; true when a link's details changed
    pub fn on_hci(&mut self, ev: u8, p: &[u8], streaming: bool) -> bool {
        // Any answer gives BTstack its slot back: one command is out at a
        // time, so it was ours or ours was answered before
        if matches!(ev, HCI_EVENT_COMMAND_COMPLETE | HCI_EVENT_COMMAND_STATUS) {
            self.in_flight = None;
        }
        match ev {
            HCI_EVENT_QOS_SETUP_COMPLETE => {
                match u8_at(p, 2) {
                    Some(ERROR_CODE_SUCCESS) => tracing::info!("link details: poll interval of 7.5 ms accepted"),
                    status => tracing::info!("link details: short poll interval refused ({status:02X?})"),
                }
                false
            }
            HCI_EVENT_COMMAND_COMPLETE => {
                let (Some(opcode), Some(status)) = (le16(p, 3), u8_at(p, 5)) else { return false };
                if opcode == HCI_OPCODE_READ_LOCAL_SUPPORTED_COMMANDS {
                    if let (ERROR_CODE_SUCCESS, Some(bitmap)) = (status, p.get(6..70)) {
                        let mut s = [0u8; 64];
                        s.copy_from_slice(bitmap);
                        self.supported = Some(s);
                        let skipped: Vec<LinkRead> = LinkRead::ALL.into_iter().filter(|&r| !self.listed(r)).collect();
                        if !skipped.is_empty() {
                            tracing::info!("link details: the controller does not list {skipped:?}, not sent");
                        }
                    }
                    return false;
                }
                if !Self::ours(opcode) {
                    return false;
                }
                // Return parameters: status, handle, then the value
                let handle = le16(p, 6).map(|h| h & 0x0FFF);
                if status != ERROR_CODE_SUCCESS {
                    self.refused(opcode, status);
                }
                let ok = status == ERROR_CODE_SUCCESS;
                let Some(acl) = handle.and_then(|h| self.links.get_mut(&h)) else { return false };
                match opcode {
                    HCI_OPCODE_READ_FAILED_CONTACT_COUNTER => {
                        let v = le16(p, 8).filter(|_| ok);
                        let now = Instant::now();
                        if let Some(v) = v {
                            if let Some((prev, at)) = acl.fcc_last {
                                let rises = failed_contact_rises(prev, v);
                                acl.d.failed_contacts_stream += rises;
                                let secs = now.duration_since(at).as_secs_f64();
                                acl.d.failed_contacts_per_second = (secs > 0.0).then(|| rises as f64 / secs);
                            } else {
                                acl.d.failed_contacts_stream += u64::from(v);
                            }
                            tracing::trace!("link details: failed contacts {v}");
                        } else {
                            acl.d.failed_contacts_per_second = None;
                        }
                        acl.d.failed_contacts = v;
                        acl.fcc_last = v.map(|v| (v, now));
                    }
                    HCI_OPCODE_READ_CLOCK => {
                        // CLK[27:0] in 312.5 µs ticks, kept as the low 32
                        // bits of its µs (a time to play has 32). That
                        // value jumps where CLK wraps (every 23.3 h): the
                        // encoder takes the jump as a new time base
                        acl.d.piconet_clock = p.get(8..12).filter(|_| ok).map(|b| {
                            let ticks = u32::from_le_bytes([b[0], b[1], b[2], b[3]]) & 0x0FFF_FFFF;
                            ((u64::from(ticks) * 625 / 2) as u32, Instant::now())
                        });
                    }
                    HCI_OPCODE_READ_LINK_QUALITY => {
                        acl.d.link_quality = u8_at(p, 8).filter(|_| ok);
                        tracing::trace!("link details: link quality {:?}", acl.d.link_quality);
                    }
                    HCI_OPCODE_READ_LINK_SUPERVISION_TIMEOUT => {
                        acl.d.supervision_timeout_slots = le16(p, 8).filter(|_| ok);
                        tracing::debug!(
                            "link details: supervision timeout {:?} slots",
                            acl.d.supervision_timeout_slots
                        );
                    }
                    _ => return false,
                }
                true
            }
            HCI_EVENT_COMMAND_STATUS => {
                // Read Remote Version answers with an event later; a refusal
                // comes as the status
                if let (Some(status), Some(opcode)) = (u8_at(p, 2), le16(p, 4))
                    && status != ERROR_CODE_SUCCESS
                    && Self::ours(opcode)
                {
                    self.refused(opcode, status);
                }
                // Switch Role not taken: no Role Change follows, the clock
                // is read on the link as it is (one Switch Role is out at
                // a time)
                if let (Some(status), Some(HCI_OPCODE_SWITCH_ROLE)) = (u8_at(p, 2), le16(p, 4))
                    && status != ERROR_CODE_SUCCESS
                    && let Some(&handle) = self.links.iter().find(|(_, a)| a.central_asked.is_some()).map(|(h, _)| h)
                {
                    tracing::info!("role switch to central not taken (0x{status:02X})");
                    self.central_answered(handle);
                }
                false
            }
            HCI_EVENT_READ_REMOTE_VERSION_INFORMATION_COMPLETE => {
                let (Some(status), Some(handle), Some(lmp_version), Some(company_id), Some(lmp_subversion)) =
                    (u8_at(p, 2), le16(p, 3), u8_at(p, 5), le16(p, 6), le16(p, 8))
                else {
                    return false;
                };
                let Some(acl) = self.links.get_mut(&(handle & 0x0FFF)) else { return false };
                if status != ERROR_CODE_SUCCESS {
                    tracing::debug!("link details: remote version not read (0x{status:02X})");
                    return false;
                }
                acl.d.remote_version = Some(RemoteVersion { lmp_version, company_id, lmp_subversion });
                if acl.le {
                    // Logged by LeCore, without the address
                    return false;
                }
                tracing::info!(
                    "remote controller of {}: company 0x{company_id:04X} ({}), LMP version {lmp_version}, subversion 0x{lmp_subversion:04X}",
                    addr_str(&acl.addr),
                    crate::chips::company_name(company_id).unwrap_or("unknown")
                );
                true
            }
            HCI_EVENT_READ_REMOTE_SUPPORTED_FEATURES_COMPLETE => {
                let (Some(status), Some(handle), Some(bytes)) = (u8_at(p, 2), le16(p, 3), p.get(5..13)) else {
                    return false;
                };
                let Some(acl) = self.links.get_mut(&(handle & 0x0FFF)) else { return false };
                if status != ERROR_CODE_SUCCESS {
                    return false;
                }
                let mut raw = [0u8; 8];
                raw.copy_from_slice(bytes);
                let f = RemoteFeatures(raw);
                acl.d.remote_features = Some(f);
                tracing::info!(
                    "remote features of {}: {raw:02X?} (EDR 2 Mbps {}, 3 Mbps {}, largest packet {})",
                    addr_str(&acl.addr),
                    f.edr_2m(),
                    f.edr_3m(),
                    best_packet(&f)
                );
                true
            }
            HCI_EVENT_ROLE_CHANGE => {
                let (Some(status), Some(addr), Some(role)) = (u8_at(p, 2), addr_at(p, 3), u8_at(p, 9)) else {
                    return false;
                };
                let Some((&handle, acl)) = self.links.iter_mut().find(|(_, a)| a.addr == addr && !a.le) else {
                    return false;
                };
                if status != ERROR_CODE_SUCCESS {
                    if acl.central_asked.is_some() {
                        // The device stays the central: its piconet clock
                        tracing::info!("role switch to central with {} failed (0x{status:02X})", addr_str(&addr));
                        self.central_answered(handle);
                    } else {
                        tracing::debug!("role change of {} failed (0x{status:02X})", addr_str(&addr));
                    }
                    return false;
                }
                let central = role == 0;
                if acl.d.central != Some(central) {
                    acl.d.role_changes += 1;
                    // The piconet is the other device's now, and so is its
                    // clock: the reading is of the old one
                    acl.d.piconet_clock = None;
                    acl.types_due |= acl.d.by_device == Some(true);
                }
                acl.d.central = Some(central);
                acl.central_asked = None;
                let read_clock = acl.clock_wanted && acl.d.piconet_clock.is_none();
                tracing::info!(
                    "role change: {} with {}",
                    if central { "central" } else { "peripheral" },
                    addr_str(&addr)
                );
                if read_clock {
                    self.queue(LinkRead::PiconetClock, handle);
                }
                if streaming {
                    self.give_packet_types(handle);
                }
                true
            }
            HCI_EVENT_CONNECTION_PACKET_TYPE_CHANGED => {
                let (Some(status), Some(handle), Some(types)) = (u8_at(p, 2), le16(p, 3), le16(p, 5)) else {
                    return false;
                };
                tracing::info!("ACL packet types of 0x{:04x}: 0x{types:04x} (status 0x{status:02X})", handle & 0x0FFF);
                false
            }
            HCI_EVENT_MAX_SLOTS_CHANGED => {
                let (Some(handle), Some(slots)) = (le16(p, 2), u8_at(p, 4)) else { return false };
                tracing::info!("ACL link 0x{:04x}: up to {slots}-slot packets", handle & 0x0FFF);
                false
            }
            HCI_EVENT_MODE_CHANGE => {
                let (Some(status), Some(handle), Some(mode), Some(interval)) =
                    (u8_at(p, 2), le16(p, 3), u8_at(p, 5), le16(p, 6))
                else {
                    return false;
                };
                if status != ERROR_CODE_SUCCESS {
                    return false;
                }
                let Some(acl) = self.links.get_mut(&(handle & 0x0FFF)) else { return false };
                let mode = LinkMode::from_hci(mode);
                if mode == Some(LinkMode::Sniff) && acl.d.mode != Some(LinkMode::Sniff) {
                    acl.d.sniff_entries += 1;
                }
                acl.d.mode = mode;
                acl.d.sniff_interval_slots = (mode == Some(LinkMode::Sniff)).then_some(interval);
                let line = format!("mode change of {}: {mode:?}, interval {interval} slots", addr_str(&acl.addr));
                if streaming {
                    tracing::info!("{line}");
                } else {
                    tracing::debug!("{line}");
                }
                true
            }
            HCI_EVENT_LINK_SUPERVISION_TIMEOUT_CHANGED => {
                let (Some(handle), Some(timeout)) = (le16(p, 2), le16(p, 4)) else { return false };
                let Some(acl) = self.links.get_mut(&(handle & 0x0FFF)) else { return false };
                acl.d.supervision_timeout_slots = Some(timeout);
                tracing::debug!("link details: supervision timeout changed to {timeout} slots");
                true
            }
            _ => false,
        }
    }

    /// The remote device's features on the link `handle`, once read
    /// The Device ID record `addr` lists (None: none), read over its
    /// classic link
    pub fn device_id_read(&mut self, addr: [u8; 6], id: Option<crate::sdp_services::DeviceId>) {
        for acl in self.links.values_mut().filter(|a| a.addr == addr && !a.le) {
            acl.d.device_id = id;
        }
    }

    pub fn features(&self, handle: u16) -> Option<RemoteFeatures> {
        self.links.get(&handle).and_then(|a| a.d.remote_features)
    }

    /// Puts the details of `a2dp` (the A2DP link's handle) into the stats;
    /// nothing without it
    pub fn publish(&self, stats: &LinkStats, a2dp: Option<u16>) {
        let mut d = a2dp.and_then(|h| self.links.get(&h)).map(|a| a.d.clone()).unwrap_or_default();
        d.piconet_clock_unavailable = self.piconet_clock_unavailable();
        stats.set_link(d);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_contacts_start_over_after_a_packet_gets_through() {
        assert_eq!(failed_contact_rises(0, 0), 0);
        assert_eq!(failed_contact_rises(2, 5), 3);
        // Reset to 0 by a packet that got through, then 1 more given up
        assert_eq!(failed_contact_rises(5, 1), 1);
    }

    #[test]
    fn largest_packet_by_features() {
        let f = |b0: u8, b3: u8, b4: u8, b5: u8| RemoteFeatures([b0, 0, 0, b3, b4, b5, 0, 0]);
        assert_eq!(best_packet(&f(0x03, 0x06, 0x80, 0x01)), "3-DH5");
        assert_eq!(best_packet(&f(0x03, 0x02, 0x80, 0x01)), "2-DH5");
        assert_eq!(best_packet(&f(0x03, 0x06, 0x80, 0x00)), "3-DH3");
        assert_eq!(best_packet(&f(0x03, 0x04, 0x00, 0x00)), "3-DH1");
        assert_eq!(best_packet(&f(0x03, 0x00, 0x00, 0x00)), "DH5");
        assert_eq!(best_packet(&f(0x01, 0x00, 0x00, 0x00)), "DH3");
        assert_eq!(best_packet(&f(0x00, 0x00, 0x00, 0x00)), "DH1");
    }

    fn tracker_with(handle: u16, addr: [u8; 6]) -> LinkTracker {
        let mut t = LinkTracker::default();
        let d = LinkDetails { central: Some(true), mode: Some(LinkMode::Active), ..Default::default() };
        t.links.insert(
            handle,
            Acl {
                addr,
                d,
                fcc_last: None,
                sniff_off: false,
                clock_wanted: false,
                central_asked: None,
                central_tried: false,
                types_due: false,
                le: false,
            },
        );
        t
    }

    fn role_change(addr: [u8; 6], role: u8) -> Vec<u8> {
        let mut p = vec![HCI_EVENT_ROLE_CHANGE, 8, 0];
        p.extend(addr.iter().rev());
        p.push(role);
        p
    }

    fn command_complete(opcode: u16, ret: &[u8]) -> Vec<u8> {
        let mut p = vec![HCI_EVENT_COMMAND_COMPLETE, (3 + ret.len()) as u8, 1];
        p.extend_from_slice(&opcode.to_le_bytes());
        p.extend_from_slice(ret);
        p
    }

    #[test]
    fn readings_and_refusals() {
        let mut t = tracker_with(0x0B, [1, 2, 3, 4, 5, 6]);
        let lq = command_complete(HCI_OPCODE_READ_LINK_QUALITY, &[0, 0x0B, 0, 200]);
        assert!(t.on_hci(HCI_EVENT_COMMAND_COMPLETE, &lq, true));
        assert_eq!(t.links[&0x0B].d.link_quality, Some(200));
        // The controller does not know the command: None, never asked again
        let fcc = command_complete(HCI_OPCODE_READ_FAILED_CONTACT_COUNTER, &[0x01, 0x0B, 0, 0, 0]);
        t.reads.push_back((LinkRead::FailedContacts, 0x0B));
        assert!(t.on_hci(HCI_EVENT_COMMAND_COMPLETE, &fcc, true));
        assert_eq!(t.links[&0x0B].d.failed_contacts, None);
        assert!(t.reads.is_empty());
        t.queue(LinkRead::FailedContacts, 0x0B);
        t.queue(LinkRead::LinkQuality, 0x0B);
        assert_eq!(t.reads, [(LinkRead::LinkQuality, 0x0B)]);
        // Another controller after HCI starts over
        t.reset();
        t.queue(LinkRead::FailedContacts, 0x0B);
        assert_eq!(t.reads.len(), 1);
    }

    #[test]
    fn piconet_clock_reading_is_per_handle() {
        let mut t = tracker_with(0x0b, [1; 6]);
        let packet = command_complete(HCI_OPCODE_READ_CLOCK, &[0, 0x0b, 0, 3, 0, 0, 0, 0, 0]);
        assert!(t.on_hci(HCI_EVENT_COMMAND_COMPLETE, &packet, false));
        assert_eq!(t.links[&0x0b].d.piconet_clock.unwrap().0, 937);
        t.disconnected(0x0b);
        assert!(!t.on_hci(HCI_EVENT_COMMAND_COMPLETE, &packet, false));
    }

    #[test]
    fn the_piconet_clock_is_read_again_with_each_poll_and_after_a_role_change() {
        let addr = [1, 2, 3, 4, 5, 6];
        let mut t = tracker_with(0x0B, addr);
        let clock = (LinkRead::PiconetClock, 0x0B);
        // Not for a link that carries no source-timed stream
        let mut role = vec![HCI_EVENT_ROLE_CHANGE, 8, 0];
        role.extend_from_slice(&[6, 5, 4, 3, 2, 1]);
        role.push(0);
        assert!(t.on_hci(HCI_EVENT_ROLE_CHANGE, &role, false));
        assert!(!t.reads.contains(&clock));
        assert!(!t.piconet_clock_wanted(0x0B));
        assert_eq!(t.reads.iter().filter(|&&r| r == clock).count(), 1);
        t.reads.clear();
        let answer = command_complete(HCI_OPCODE_READ_CLOCK, &[0, 0x0B, 0, 3, 0, 0, 0, 0, 0]);
        assert!(t.on_hci(HCI_EVENT_COMMAND_COMPLETE, &answer, false));
        assert!(t.links[&0x0B].d.piconet_clock.is_some());
        // The other device's piconet now: the reading goes, another is asked for
        role[9] = 1;
        assert!(t.on_hci(HCI_EVENT_ROLE_CHANGE, &role, false));
        assert_eq!(t.links[&0x0B].d.piconet_clock, None);
        assert!(t.reads.contains(&clock));
    }

    #[test]
    fn as_the_peripheral_the_clock_waits_for_a_switch_to_central() {
        let addr = [1, 2, 3, 4, 5, 6];
        let clock = (LinkRead::PiconetClock, 0x0B);
        let mut role = vec![HCI_EVENT_ROLE_CHANGE, 8, 0];
        role.extend_from_slice(&[6, 5, 4, 3, 2, 1]);
        role.push(0);

        // Switched: the reading is of our own piconet
        let mut t = tracker_with(0x0B, addr);
        t.links.get_mut(&0x0B).unwrap().d.central = Some(false);
        assert!(t.piconet_clock_wanted(0x0B));
        assert!(!t.reads.contains(&clock));
        assert!(t.on_hci(HCI_EVENT_ROLE_CHANGE, &role, false));
        assert_eq!(t.links[&0x0B].d.central, Some(true));
        assert!(t.reads.contains(&clock));
        // Asked once per link
        t.reads.clear();
        t.links.get_mut(&0x0B).unwrap().d.central = Some(false);
        assert!(!t.piconet_clock_wanted(0x0B));
        assert!(t.reads.contains(&clock));

        // Refused by the device: read as it is
        let mut t = tracker_with(0x0B, addr);
        t.links.get_mut(&0x0B).unwrap().d.central = Some(false);
        assert!(t.piconet_clock_wanted(0x0B));
        role[2] = 0x21;
        assert!(!t.on_hci(HCI_EVENT_ROLE_CHANGE, &role, false));
        assert_eq!(t.links[&0x0B].d.central, Some(false));
        assert!(t.reads.contains(&clock));

        // Not taken by the controller
        let mut t = tracker_with(0x0B, addr);
        t.links.get_mut(&0x0B).unwrap().d.central = Some(false);
        assert!(t.piconet_clock_wanted(0x0B));
        let mut status = vec![HCI_EVENT_COMMAND_STATUS, 4, 0x0C, 1];
        status.extend_from_slice(&HCI_OPCODE_SWITCH_ROLE.to_le_bytes());
        assert!(!t.on_hci(HCI_EVENT_COMMAND_STATUS, &status, false));
        assert!(t.reads.contains(&clock));

        // No answer at all
        let mut t = tracker_with(0x0B, addr);
        t.links.get_mut(&0x0B).unwrap().d.central = Some(false);
        assert!(t.piconet_clock_wanted(0x0B));
        let asked = t.links[&0x0B].central_asked.unwrap();
        t.central_overdue(asked + CENTRAL_WAIT / 2);
        assert!(!t.reads.contains(&clock));
        t.central_overdue(asked + CENTRAL_WAIT);
        assert!(t.reads.contains(&clock));

        // Already the central: read now, nothing asked
        let mut t = tracker_with(0x0B, addr);
        assert!(!t.piconet_clock_wanted(0x0B));
        assert!(t.reads.contains(&clock));
    }

    #[test]
    fn a_controller_without_read_clock_says_so() {
        let stats = LinkStats::default();
        let mut t = tracker_with(0x0B, [1; 6]);
        t.publish(&stats, Some(0x0B));
        assert!(!stats.link().piconet_clock_unavailable);
        // Not in its supported commands
        t.supported = Some([0; 64]);
        t.piconet_clock_wanted(0x0B);
        assert!(t.reads.is_empty());
        t.publish(&stats, Some(0x0B));
        assert!(stats.link().piconet_clock_unavailable);
        // Listed, but refused as unknown
        t.supported = None;
        let refusal = command_complete(HCI_OPCODE_READ_CLOCK, &[ERROR_CODE_UNKNOWN_HCI_COMMAND]);
        t.on_hci(HCI_EVENT_COMMAND_COMPLETE, &refusal, false);
        t.publish(&stats, Some(0x0B));
        assert!(stats.link().piconet_clock_unavailable);
    }

    #[test]
    fn commands_the_controller_does_not_list_are_not_sent() {
        let mut t = tracker_with(0x0B, [1; 6]);
        // Supported commands: Read Remote Version and Link Quality only
        let mut bitmap = [0u8; 64];
        bitmap[2] = 0x80;
        bitmap[15] = 0x10;
        let mut ret = vec![0];
        ret.extend_from_slice(&bitmap);
        let p = command_complete(HCI_OPCODE_READ_LOCAL_SUPPORTED_COMMANDS, &ret);
        assert!(!t.on_hci(HCI_EVENT_COMMAND_COMPLETE, &p, false));
        // Kept over the reset when HCI is up
        t.reset();
        for r in LinkRead::ALL {
            t.queue(r, 0x0B);
        }
        assert_eq!(t.reads, [(LinkRead::LinkQuality, 0x0B), (LinkRead::RemoteVersion, 0x0B)]);
    }

    #[test]
    fn packet_types_are_set_again_after_a_voice_link() {
        let mut t = tracker_with(0x0B, [1; 6]);
        // Only for a link we know, once while queued
        t.voice_link_ended(0x0C, false);
        assert!(t.reads.is_empty());
        t.voice_link_ended(0x0B, false);
        t.voice_link_ended(0x0B, false);
        assert_eq!(t.reads, [(LinkRead::PacketTypes, 0x0B)]);
        // A controller without the command: never sent again
        t.reads.clear();
        let mut p = vec![HCI_EVENT_COMMAND_STATUS, 4, 0x01, 1];
        p.extend_from_slice(&HCI_OPCODE_CHANGE_CONNECTION_PACKET_TYPE.to_le_bytes());
        assert!(!t.on_hci(HCI_EVENT_COMMAND_STATUS, &p, true));
        t.voice_link_ended(0x0B, false);
        assert!(t.reads.is_empty());
    }

    /// Issue #1298: accepting a connection names no packet types
    #[test]
    fn a_link_the_device_opened_gets_its_packet_types_with_the_stream() {
        let types = (LinkRead::PacketTypes, 0x0B);
        let by_device = |by_device: bool| {
            let mut t = tracker_with(0x0B, [1; 6]);
            let acl = t.links.get_mut(&0x0B).unwrap();
            (acl.d.by_device, acl.d.central, acl.types_due) = (Some(by_device), Some(!by_device), by_device);
            t
        };
        let mut t = by_device(true);
        // The headphones hand over the central's role before the stream
        assert!(t.on_hci(HCI_EVENT_ROLE_CHANGE, &role_change([1; 6], 0), false));
        assert!(!t.reads.contains(&types));
        t.stream_started(Some(0x0B));
        assert!(t.reads.contains(&types));
        // Once: not with each start
        t.reads.clear();
        t.stream_stopped(Some(0x0B));
        t.stream_started(Some(0x0B));
        assert!(!t.reads.contains(&types));
        // The roles switched while it plays: again, at once
        assert!(t.on_hci(HCI_EVENT_ROLE_CHANGE, &role_change([1; 6], 1), true));
        assert!(t.reads.contains(&types));
        // The same role told again is no switch
        t.reads.clear();
        assert!(t.on_hci(HCI_EVENT_ROLE_CHANGE, &role_change([1; 6], 1), true));
        assert!(!t.reads.contains(&types));

        // A link the PC opened named them when it was created
        let mut t = by_device(false);
        t.on_hci(HCI_EVENT_ROLE_CHANGE, &role_change([1; 6], 1), false);
        t.stream_started(Some(0x0B));
        assert!(!t.reads.contains(&types));
    }

    #[test]
    fn sniff_is_refused_while_a_stream_runs() {
        let mut t = tracker_with(0x0B, [1; 6]);
        // Nothing to take back while no stream has run
        t.stream_stopped(Some(0x0B));
        assert!(t.reads.is_empty());
        t.stream_started(Some(0x0B));
        t.stream_started(Some(0x0B));
        assert_eq!(t.reads, [(LinkRead::SniffOff, 0x0B)]);
        // Sent, then the stream stops
        t.reads.clear();
        t.stream_stopped(Some(0x0B));
        t.stream_stopped(Some(0x0B));
        assert_eq!(t.reads, [(LinkRead::SniffOn, 0x0B)]);
        // The next stream starts before that went out (a codec change): neither
        t.stream_started(Some(0x0B));
        assert!(t.reads.is_empty());
        // ... and sniff stays refused: nothing more to send for it
        t.stream_started(Some(0x0B));
        assert!(t.reads.is_empty());
        // No link, or another one: nothing
        t.stream_stopped(None);
        t.stream_started(Some(0x0C));
        assert!(t.reads.is_empty());
    }

    #[test]
    fn a_stream_asks_once_for_a_short_poll_interval() {
        let mut t = tracker_with(0x0B, [1; 6]);
        t.short_poll(Some(0x0B));
        t.short_poll(Some(0x0B));
        assert_eq!(t.reads, [(LinkRead::ShortPoll, 0x0B)]);
        // No link, or another one: nothing
        t.reads.clear();
        t.short_poll(None);
        t.short_poll(Some(0x0C));
        assert!(t.reads.is_empty());
        // The headphones are the central: theirs to decide
        t.links.get_mut(&0x0B).unwrap().d.central = Some(false);
        t.short_poll(Some(0x0B));
        assert!(t.reads.is_empty());
        // A controller that does not list QoS Setup (octet 4, bit 6)
        let mut t = tracker_with(0x0B, [1; 6]);
        let mut listed = [0xFF; 64];
        listed[4] = 0xBF;
        t.supported = Some(listed);
        t.short_poll(Some(0x0B));
        assert!(t.reads.is_empty());
    }

    #[test]
    fn sniff_is_refused_from_a_voice_link_until_the_stream_stops() {
        let mut t = tracker_with(0x0B, [1; 6]);
        t.voice_link_ended(0x0B, true);
        t.voice_link_ended(0x0B, true);
        assert_eq!(t.reads, [(LinkRead::PacketTypes, 0x0B), (LinkRead::SniffOff, 0x0B)]);
        // Sent, then the stream starts: still refused, until it stops
        t.reads.clear();
        t.stream_started(Some(0x0B));
        assert!(t.reads.is_empty());
        t.stream_stopped(Some(0x0B));
        assert_eq!(t.reads, [(LinkRead::SniffOn, 0x0B)]);
        // The next voice link opens before the refusal went out: neither
        t.reads.clear();
        t.voice_link_ended(0x0B, true);
        t.voice_link_started([1; 6]);
        assert_eq!(t.reads, [(LinkRead::PacketTypes, 0x0B)]);
        t.reads.clear();
        // Sent, then another voice link instead of the stream
        t.voice_link_ended(0x0B, true);
        t.reads.clear();
        t.voice_link_started([2; 6]);
        assert!(t.reads.is_empty());
        t.voice_link_started([1; 6]);
        assert_eq!(t.reads, [(LinkRead::SniffOn, 0x0B)]);
        // A voice link with no stream to resume: sniff stays allowed
        t.reads.clear();
        t.voice_link_ended(0x0B, false);
        assert_eq!(t.reads, [(LinkRead::PacketTypes, 0x0B)]);
        // A controller without the command
        t.reads.clear();
        let p = command_complete(HCI_OPCODE_WRITE_LINK_POLICY_SETTINGS, &[0x01, 0x0B, 0x00]);
        assert!(!t.on_hci(HCI_EVENT_COMMAND_COMPLETE, &p, true));
        t.voice_link_ended(0x0B, true);
        t.stream_started(Some(0x0B));
        assert_eq!(t.reads, [(LinkRead::PacketTypes, 0x0B)]);
    }

    #[test]
    fn an_unanswered_command_counts_as_unsupported() {
        let mut t = tracker_with(0x0B, [1; 6]);
        let sent = Instant::now();
        t.in_flight = Some((HCI_OPCODE_READ_REMOTE_VERSION_INFORMATION, sent));
        t.reads.push_back((LinkRead::LinkQuality, 0x0B));
        assert_eq!(t.overdue(sent + COMMAND_TIMEOUT / 2), None);
        // A timer that fired early waits for the rest
        let early = sent + COMMAND_TIMEOUT - Duration::from_micros(300);
        assert_eq!(t.overdue(early), None);
        assert_eq!(t.due_in(early), Some(Duration::from_micros(300)));
        assert_eq!(t.due_in(sent + COMMAND_TIMEOUT), None);
        assert_eq!(t.overdue(sent + COMMAND_TIMEOUT), Some(HCI_OPCODE_READ_REMOTE_VERSION_INFORMATION));
        assert_eq!(t.due_in(sent + COMMAND_TIMEOUT), None);
        // Once only, the other readings stay queued, never asked again
        assert_eq!(t.overdue(sent + COMMAND_TIMEOUT * 2), None);
        assert_eq!(t.reads, [(LinkRead::LinkQuality, 0x0B)]);
        t.queue(LinkRead::RemoteVersion, 0x0B);
        assert_eq!(t.reads.len(), 1);
        // Answered in time: nothing overdue
        t.in_flight = Some((HCI_OPCODE_READ_LINK_QUALITY, sent));
        let lq = command_complete(HCI_OPCODE_READ_LINK_QUALITY, &[0, 0x0B, 0, 200]);
        t.on_hci(HCI_EVENT_COMMAND_COMPLETE, &lq, true);
        assert_eq!(t.overdue(sent + COMMAND_TIMEOUT * 2), None);
        // A new HCI session tries it again
        t.reset();
        t.queue(LinkRead::RemoteVersion, 0x0B);
        assert_eq!(t.reads, [(LinkRead::RemoteVersion, 0x0B)]);
    }

    #[test]
    fn failed_contacts_add_up_per_stream() {
        let mut t = tracker_with(0x0B, [1, 2, 3, 4, 5, 6]);
        let read = |t: &mut LinkTracker, v: u16| {
            let p = command_complete(HCI_OPCODE_READ_FAILED_CONTACT_COUNTER, &[0, 0x0B, 0, v as u8, (v >> 8) as u8]);
            t.on_hci(HCI_EVENT_COMMAND_COMPLETE, &p, true);
        };
        read(&mut t, 0);
        read(&mut t, 3);
        read(&mut t, 1);
        assert_eq!(t.links[&0x0B].d.failed_contacts, Some(1));
        assert_eq!(t.links[&0x0B].d.failed_contacts_stream, 4);
        t.stream_started(Some(0x0B));
        assert_eq!(t.links[&0x0B].d.failed_contacts_stream, 0);
    }

    #[test]
    fn an_le_link_has_its_remote_version_read_and_stays_apart() {
        // A dual-mode headset: its classic link and its LE link, same address
        let addr = [0x11, 0x22, 0x33, 0x44, 0x55, 0x66];
        let mut t = tracker_with(0x0B, addr);
        t.le_connected(0x40, addr);
        assert_eq!(t.reads.iter().copied().collect::<Vec<_>>(), [(LinkRead::RemoteVersion, 0x40)]);
        // Kept, not published (the LE core keeps and logs it)
        let v = [HCI_EVENT_READ_REMOTE_VERSION_INFORMATION_COMPLETE, 8, 0, 0x40, 0, 12, 0x1D, 0x00, 0x34, 0x12];
        assert!(!t.on_hci(v[0], &v, false));
        assert_eq!(t.links[&0x40].d.remote_version.unwrap().company_id, 0x001D);
        assert!(t.links[&0x0B].d.remote_version.is_none());
        // The address means the classic link
        let mut r = vec![HCI_EVENT_ROLE_CHANGE, 8, 0];
        r.extend(addr.iter().rev());
        r.push(1);
        assert!(t.on_hci(r[0], &r, true));
        assert_eq!((t.links[&0x0B].d.central, t.links[&0x40].d.central), (Some(false), None));
        t.disconnected(0x40);
        assert!(!t.links.contains_key(&0x40));
    }

    #[test]
    fn remote_chip_role_and_mode() {
        let addr = [0x11, 0x22, 0x33, 0x44, 0x55, 0x66];
        let mut t = tracker_with(0x0B, addr);
        // Status, handle, LMP version 12, Airoha, subversion 0x1234
        let v = [HCI_EVENT_READ_REMOTE_VERSION_INFORMATION_COMPLETE, 8, 0, 0x0B, 0, 12, 0x94, 0x00, 0x34, 0x12];
        assert!(t.on_hci(v[0], &v, false));
        let rv = t.links[&0x0B].d.remote_version.unwrap();
        assert_eq!((rv.lmp_version, rv.company_id, rv.lmp_subversion), (12, 0x0094, 0x1234));
        let f = [HCI_EVENT_READ_REMOTE_SUPPORTED_FEATURES_COMPLETE, 11, 0, 0x0B, 0, 0x03, 0, 0, 0x06, 0x80, 0x01, 0, 0];
        assert!(t.on_hci(f[0], &f, false));
        assert_eq!(best_packet(&t.links[&0x0B].d.remote_features.unwrap()), "3-DH5");
        // Role Change carries the address (little-endian on the wire)
        let mut r = vec![HCI_EVENT_ROLE_CHANGE, 8, 0];
        r.extend(addr.iter().rev());
        r.push(1);
        assert!(t.on_hci(r[0], &r, true));
        assert_eq!((t.links[&0x0B].d.central, t.links[&0x0B].d.role_changes), (Some(false), 1));
        // Sniff at 800 slots, then active
        let m = |mode: u8| [HCI_EVENT_MODE_CHANGE, 6, 0, 0x0B, 0, mode, 0x20, 0x03];
        assert!(t.on_hci(HCI_EVENT_MODE_CHANGE, &m(2), true));
        assert_eq!(t.links[&0x0B].d.sniff_interval_slots, Some(800));
        t.on_hci(HCI_EVENT_MODE_CHANGE, &m(0), true);
        t.on_hci(HCI_EVENT_MODE_CHANGE, &m(2), true);
        assert_eq!(t.links[&0x0B].d.sniff_entries, 2);
        assert_eq!(t.links[&0x0B].d.mode, Some(LinkMode::Sniff));
        let lsto = [HCI_EVENT_LINK_SUPERVISION_TIMEOUT_CHANGED, 4, 0x0B, 0, 0x80, 0x0C];
        assert!(t.on_hci(lsto[0], &lsto, true));
        assert_eq!(t.links[&0x0B].d.supervision_timeout_slots, Some(0x0C80));
        // Another link's events leave it alone
        let other = [HCI_EVENT_MODE_CHANGE, 6, 0, 0x0C, 0, 0, 0, 0];
        assert!(!t.on_hci(other[0], &other, true));
    }

    #[test]
    fn publishes_the_a2dp_link_only() {
        let t = &mut tracker_with(0x0B, [1; 6]);
        let stats = LinkStats::default();
        t.publish(&stats, Some(0x0B));
        assert_eq!(stats.link().central, Some(true));
        t.publish(&stats, None);
        assert_eq!(stats.link(), LinkDetails::default());
    }

    #[test]
    fn keeps_the_device_id_of_the_classic_link() {
        let t = &mut tracker_with(0x0B, [1; 6]);
        let id = crate::sdp_services::DeviceId { source: 1, vendor: 0x0094, product: 0x1234 };
        // Another device's record changes nothing
        t.device_id_read([2; 6], Some(id));
        let stats = LinkStats::default();
        t.publish(&stats, Some(0x0B));
        assert_eq!(stats.link().device_id, None);
        t.device_id_read([1; 6], Some(id));
        t.publish(&stats, Some(0x0B));
        assert_eq!(stats.link().device_id, Some(id));
        // Read again without a record
        t.device_id_read([1; 6], None);
        t.publish(&stats, Some(0x0B));
        assert_eq!(stats.link().device_id, None);
    }
}
