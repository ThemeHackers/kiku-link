//! L2CAP: signalling and channels in basic mode (Core Vol 3 Part A).

use crate::hci::command as cmd;
use crate::host::Then;
use crate::wire::Reader;
use crate::{Event, Failure, Host, Reply, Ticket, sdp};

/// Names a channel for as long as the host lives
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct ChannelId(pub(crate) u32);

pub(crate) struct Channel {
    pub link: u16,
    pub psm: u16,
    /// The CID on this side and on the other (0: not known yet)
    local: u16,
    remote: u16,
    user: User,
    /// The longest payload the other side takes
    pub mtu: usize,
    we_configured: bool,
    they_configured: bool,
    /// Who waits for it to open, or to close
    ticket: Option<Ticket>,
    closing: bool,
    /// The identifier of our request to open it; None: the other side asked
    request: Option<u8>,
    /// Its user knows that it is open
    announced: bool,
}

/// The other side wants a channel ([`Event::ChannelRequested`]). Without an
/// answer it waits, as with a device that ignores it
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChannelRequest {
    pub link: u16,
    pub psm: u16,
    identifier: u8,
    remote: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelAnswer {
    /// Accepted, if the PSM is listened on
    Accept,
    /// With this result (4.3), 4 is "no resources"
    Refuse(u16),
    /// Accepted, but this side never sends its configuration: the channel does
    /// not open
    LeaveUnconfigured,
}

/// The other side wants to close a channel ([`Event::CloseHeld`])
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CloseRequest {
    pub channel: ChannelId,
    pub link: u16,
    identifier: u8,
    local: u16,
    remote: u16,
}

/// Who gets what comes over a channel
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum User {
    /// The program that uses the host
    Program,
    SdpServer,
    /// A search of this host's ([`Host::find_services`])
    SdpClient,
    Rfcomm,
}

mod cid {
    pub const SIGNALLING: u16 = 0x0001;
    pub const ATT: u16 = 0x0004;
    pub const LE_SIGNALLING: u16 = 0x0005;
    pub const SMP: u16 = 0x0006;
    pub const CLASSIC_SMP: u16 = 0x0007;
}

pub(crate) mod code {
    pub const REJECT: u8 = 0x01;
    pub const CONNECTION_REQUEST: u8 = 0x02;
    pub const CONNECTION_RESPONSE: u8 = 0x03;
    pub const CONFIGURE_REQUEST: u8 = 0x04;
    pub const CONFIGURE_RESPONSE: u8 = 0x05;
    pub const DISCONNECTION_REQUEST: u8 = 0x06;
    pub const DISCONNECTION_RESPONSE: u8 = 0x07;
    pub const ECHO_REQUEST: u8 = 0x08;
    pub const ECHO_RESPONSE: u8 = 0x09;
    pub const INFORMATION_REQUEST: u8 = 0x0A;
    pub const INFORMATION_RESPONSE: u8 = 0x0B;
    pub const PARAMETER_UPDATE_REQUEST: u8 = 0x12;
    pub const PARAMETER_UPDATE_RESPONSE: u8 = 0x13;
    pub const LE_CONNECTION_REQUEST: u8 = 0x14;
    pub const LE_CONNECTION_RESPONSE: u8 = 0x15;
    pub const CREDITS: u8 = 0x16;
}

pub(crate) mod psm {
    pub const SDP: u16 = 0x0001;
    pub const RFCOMM: u16 = 0x0003;
}

/// The longest payload this side takes: a frame of RFCOMM with 1000 bytes of
/// data and room to spare
pub(crate) const OWN_MTU: u16 = 2048;
/// Without an MTU in the configuration (5.1)
const DEFAULT_MTU: usize = 672;
const PENDING: u16 = 1;
const PSM_NOT_SUPPORTED: u16 = 2;
/// The data of a Reject: a CID nobody has
const INVALID_CID: u16 = 2;

pub(crate) fn refusal(result: u16) -> String {
    let name = match result {
        2 => "PSM not supported",
        3 => "security block",
        4 => "no resources",
        6 => "invalid source CID",
        7 => "source CID already allocated",
        _ => "refused",
    };
    format!("{name}, result {result}")
}

impl Host {
    /// Lets others open channels to a PSM
    pub fn listen(&mut self, psm: u16) {
        self.listen_with_mtu(psm, OWN_MTU);
    }

    /// The same, with the longest payload this side takes on channels opened
    /// from now on
    pub fn listen_with_mtu(&mut self, psm: u16, mtu: u16) {
        self.psms.insert(psm, mtu);
    }

    pub fn stop_listening(&mut self, psm: u16) {
        self.psms.remove(&psm);
    }

    /// Asks the application about every channel the other side wants, with
    /// [`Event::ChannelRequested`]; the answer is [`Host::answer_channel`]
    pub fn ask_about_channels(&mut self) {
        self.asks_about_channels = true;
    }

    pub fn answer_channel(&mut self, request: ChannelRequest, answer: ChannelAnswer) {
        let ChannelRequest { link, psm, identifier, remote } = request;
        match answer {
            ChannelAnswer::Accept => self.accept_channel(link, identifier, psm, remote, true),
            ChannelAnswer::LeaveUnconfigured => self.accept_channel(link, identifier, psm, remote, false),
            ChannelAnswer::Refuse(result) => {
                self.signal(link, code::CONNECTION_RESPONSE, identifier, &[0, remote, result, 0]);
            }
        }
    }

    /// The next request to close a channel of this PSM waits for
    /// [`Host::confirm_close`]; [`Event::CloseHeld`] tells of it
    pub fn hold_next_close(&mut self, psm: u16) {
        self.held_closes.insert(psm);
    }

    pub fn confirm_close(&mut self, request: CloseRequest) {
        let CloseRequest { channel, link, identifier, local, remote } = request;
        self.signal(link, code::DISCONNECTION_RESPONSE, identifier, &[local, remote]);
        self.channel_ended(channel, Failure::Closed);
    }

    /// Opens a channel; the result is a [`Reply::Channel`]
    pub fn open_channel(&mut self, link: u16, psm: u16) -> Ticket {
        self.open_channel_for(link, psm, User::Program)
    }

    pub(crate) fn open_search_channel(&mut self, link: u16) -> Option<ChannelId> {
        self.open_own_channel(link, psm::SDP, User::SdpClient)
    }

    pub(crate) fn open_rfcomm_channel(&mut self, link: u16) -> Option<ChannelId> {
        self.open_own_channel(link, psm::RFCOMM, User::Rfcomm)
    }

    /// For a part of the host, which is told without a ticket. None: no link
    fn open_own_channel(&mut self, link: u16, psm: u16, user: User) -> Option<ChannelId> {
        let ticket = self.open_channel_for(link, psm, user);
        self.tickets.forget(ticket);
        self.channels.iter().find(|(_, c)| c.ticket == Some(ticket)).map(|(id, _)| *id)
    }

    fn open_channel_for(&mut self, link: u16, psm: u16, user: User) -> Ticket {
        let ticket = self.tickets.new_ticket();
        let Some(id) = self.add_channel(link, psm, user, 0) else {
            self.fail(ticket, Failure::LinkDown);
            return ticket;
        };
        let request = self.next_identifier(link);
        let channel = self.channels.get_mut(&id).expect("just added");
        (channel.ticket, channel.request) = (Some(ticket), Some(request));
        let local = channel.local;
        self.signal(link, code::CONNECTION_REQUEST, request, &[psm, local]);
        ticket
    }

    fn add_channel(&mut self, link: u16, psm: u16, user: User, remote: u16) -> Option<ChannelId> {
        let state = self.links.get_mut(&link).filter(|l| !l.link.le)?;
        let local = state.next_cid;
        // Used once per link: a late packet never meets another channel
        state.next_cid = local.checked_add(1)?;
        let id = ChannelId(self.new_id());
        let channel = Channel {
            link,
            psm,
            local,
            remote,
            user,
            mtu: DEFAULT_MTU,
            we_configured: false,
            they_configured: false,
            ticket: None,
            closing: false,
            request: None,
            announced: false,
        };
        self.channels.insert(id, channel);
        Some(id)
    }

    /// Whether data can be sent
    pub fn is_open(&self, channel: ChannelId) -> bool {
        let classic = self.channels.get(&channel);
        classic.is_some_and(|c| c.we_configured && c.they_configured && !c.closing) || self.le_channel_is_open(channel)
    }

    /// The longest payload the other side takes
    pub fn channel_mtu(&self, channel: ChannelId) -> usize {
        self.channels.get(&channel).map_or_else(|| self.le_channel_mtu(channel), |c| c.mtu)
    }

    pub fn send(&mut self, channel: ChannelId, payload: &[u8]) {
        if self.le_channels.contains_key(&channel) {
            self.send_sdu(channel, payload);
        } else if self.is_open(channel) {
            let (link, remote) = (self.channels[&channel].link, self.channels[&channel].remote);
            self.send_frame(link, remote, payload);
        }
    }

    pub fn close_channel(&mut self, id: ChannelId) -> Ticket {
        if self.le_channels.contains_key(&id) {
            return self.close_le_channel(id);
        }
        let ticket = self.tickets.new_ticket();
        let Some(channel) = self.channels.get_mut(&id) else {
            // Closed already, which is what was wanted
            self.done(Some(ticket));
            return ticket;
        };
        let (link, remote, local) = (channel.link, channel.remote, channel.local);
        let before = channel.ticket.replace(ticket);
        channel.closing = true;
        if let Some(before) = before {
            self.fail(before, Failure::Closed);
        }
        if remote == 0 {
            // Not even answered yet
            self.channels.remove(&id);
            self.done(Some(ticket));
        } else {
            let identifier = self.next_identifier(link);
            self.signal(link, code::DISCONNECTION_REQUEST, identifier, &[remote, local]);
        }
        ticket
    }

    /// The link of these channels is gone
    pub(crate) fn channels_lost(&mut self, link: u16) {
        let lost: Vec<ChannelId> = self.channels.iter().filter(|(_, c)| c.link == link).map(|(id, _)| *id).collect();
        for id in lost {
            self.channel_ended(id, Failure::LinkDown);
        }
    }

    /// Removes a channel and tells those who wait for it or use it
    fn channel_ended(&mut self, id: ChannelId, why: Failure) {
        let was_open = self.is_open(id);
        let Some(channel) = self.channels.remove(&id) else { return };
        if let Some(ticket) = channel.ticket {
            let result = if channel.closing { Ok(Reply::Done) } else { Err(why.clone()) };
            self.tickets.finish(ticket, result);
        }
        match channel.user {
            User::Rfcomm => self.multiplexer_ended(id, &why),
            User::SdpClient => self.search_failed(id, why),
            User::Program if was_open || channel.closing => self.tell(Event::ChannelClosed { channel: id }),
            _ => {}
        }
    }

    // --- Frames

    pub(crate) fn on_frame(&mut self, handle: u16, cid: u16, payload: &[u8]) {
        let le = self.links.get(&handle).is_some_and(|l| l.link.le);
        match (cid, le) {
            (cid::SIGNALLING, false) => {
                let mut r = Reader(payload);
                // Several commands may share a frame
                while let (Some(code), Some(identifier), Some(length)) = (r.u8(), r.u8(), r.u16()) {
                    let Some(data) = r.bytes(length.into()) else { break };
                    // None: cut short, which is not worth an answer
                    let _ = self.on_signal(handle, code, identifier, data);
                }
            }
            (cid::LE_SIGNALLING, true) => _ = self.on_le_signal(handle, payload),
            (cid::ATT, true) => self.on_att(handle, payload),
            (cid::SMP, true) => self.on_smp(handle, payload),
            (cid::CLASSIC_SMP, false) => self.on_classic_smp(handle, payload),
            (_, false) => {
                let found = self.channels.iter().find(|(_, c)| c.link == handle && c.local == cid);
                if let Some((&id, channel)) = found {
                    match channel.user {
                        User::Program => self.tell(Event::ChannelData { channel: id, data: payload.to_vec() }),
                        User::Rfcomm => self.on_rfcomm_frame(id, payload),
                        User::SdpClient => self.on_search_answer(id, payload),
                        User::SdpServer => {
                            let answer = sdp::answer(&self.records, channel.mtu, payload);
                            self.send(id, &answer);
                            if let Some(link) = self.link(handle) {
                                self.tell(Event::Searched(link));
                            }
                        }
                    }
                }
            }
            (_, true) => self.on_le_packet(handle, cid, payload),
        }
    }

    pub(crate) fn send_att(&mut self, handle: u16, pdu: &[u8]) {
        self.send_frame(handle, cid::ATT, pdu);
    }

    pub(crate) fn send_smp(&mut self, handle: u16, pdu: &[u8]) {
        let le = self.links.get(&handle).is_some_and(|l| l.link.le);
        self.send_frame(handle, if le { cid::SMP } else { cid::CLASSIC_SMP }, pdu);
    }

    pub(crate) fn next_identifier(&mut self, handle: u16) -> u8 {
        let Some(link) = self.links.get_mut(&handle) else { return 1 };
        let identifier = link.next_identifier;
        // 0 is not allowed
        link.next_identifier = identifier.checked_add(1).unwrap_or(1);
        identifier
    }

    fn signal_bytes(&mut self, handle: u16, code: u8, identifier: u8, data: &[u8]) {
        let length = (data.len() as u16).to_le_bytes();
        let cid = if self.links.get(&handle).is_some_and(|l| l.link.le) { cid::LE_SIGNALLING } else { cid::SIGNALLING };
        self.send_frame(handle, cid, &[&[code, identifier], &length[..], data].concat());
    }

    pub(crate) fn signal(&mut self, handle: u16, code: u8, identifier: u8, fields: &[u16]) {
        let data: Vec<u8> = fields.iter().flat_map(|f| f.to_le_bytes()).collect();
        self.signal_bytes(handle, code, identifier, &data);
    }

    fn by_local(&self, handle: u16, local: u16) -> Option<ChannelId> {
        self.channels.iter().find(|(_, c)| c.link == handle && c.local == local).map(|(id, _)| *id)
    }

    fn on_signal(&mut self, handle: u16, code: u8, identifier: u8, data: &[u8]) -> Option<()> {
        let mut r = Reader(data);
        match code {
            code::CONNECTION_REQUEST => {
                let (psm, remote) = (r.u16()?, r.u16()?);
                if self.asks_about_channels {
                    self.tell(Event::ChannelRequested(ChannelRequest { link: handle, psm, identifier, remote }));
                } else {
                    self.accept_channel(handle, identifier, psm, remote, true);
                }
            }
            code::CONNECTION_RESPONSE => {
                let (remote, local, result) = (r.u16()?, r.u16()?, r.u16()?);
                let id = self.by_local(handle, local)?;
                match result {
                    0 => {
                        self.channels.get_mut(&id)?.remote = remote;
                        self.configure(id);
                    }
                    PENDING => {}
                    result => self.channel_ended(id, Failure::ChannelRefused(result)),
                }
            }
            code::CONFIGURE_REQUEST => {
                let (local, flags) = (r.u16()?, r.u16()?);
                let Some(id) = self.by_local(handle, local) else {
                    self.signal(handle, code::REJECT, identifier, &[INVALID_CID, local, 0]);
                    return Some(());
                };
                self.on_configure_request(id, identifier, flags, r.rest());
            }
            code::CONFIGURE_RESPONSE => {
                let (local, _flags, result) = (r.u16()?, r.u16()?, r.u16()?);
                let id = self.by_local(handle, local)?;
                const PENDING: u16 = 4;
                match result {
                    0 => {
                        self.channels.get_mut(&id)?.we_configured = true;
                        self.configured(id);
                    }
                    PENDING => {}
                    _ => _ = self.close_channel(id),
                }
            }
            code::DISCONNECTION_REQUEST => {
                let (local, remote) = (r.u16()?, r.u16()?);
                let Some(id) = self.by_local(handle, local) else {
                    self.signal(handle, code::REJECT, identifier, &[INVALID_CID, local, remote]);
                    return Some(());
                };
                let request = CloseRequest { channel: id, link: handle, identifier, local, remote };
                if self.held_closes.remove(&self.channels[&id].psm) {
                    self.tell(Event::CloseHeld(request));
                } else {
                    self.confirm_close(request);
                }
            }
            code::DISCONNECTION_RESPONSE => {
                let (_remote, local) = (r.u16()?, r.u16()?);
                let id = self.by_local(handle, local)?;
                self.channel_ended(id, Failure::Closed);
            }
            code::REJECT => {
                // Of a request to open a channel, or to close one that the
                // other side forgot
                let (&id, _) = self
                    .channels
                    .iter()
                    .find(|(_, c)| c.link == handle && (c.request == Some(identifier) && c.remote == 0 || c.closing))?;
                self.channel_ended(id, Failure::Other("the other side did not understand the request".into()));
            }
            code::ECHO_REQUEST => self.signal_bytes(handle, code::ECHO_RESPONSE, identifier, data),
            code::INFORMATION_REQUEST => {
                let kind = r.u16()?;
                // Signalling, and SMP if this side gives LE keys here
                let fixed = 1 << cid::SIGNALLING | u8::from(self.lists_classic_smp()) << cid::CLASSIC_SMP;
                let answer: &[u8] = match kind {
                    // Extended features: fixed channels
                    2 => &[2, 0, 0, 0, 0x80, 0, 0, 0],
                    // Which ones
                    3 => &[3, 0, 0, 0, fixed, 0, 0, 0, 0, 0, 0, 0],
                    _ => &[kind as u8, (kind >> 8) as u8, 1, 0],
                };
                self.signal_bytes(handle, code::INFORMATION_RESPONSE, identifier, answer);
            }
            code::ECHO_RESPONSE | code::INFORMATION_RESPONSE => {}
            _ => self.signal(handle, code::REJECT, identifier, &[0]),
        }
        Some(())
    }

    fn accept_channel(&mut self, handle: u16, identifier: u8, psm: u16, remote: u16, configure: bool) {
        let user = match psm {
            psm::SDP => Some(User::SdpServer),
            psm::RFCOMM if !self.rfcomm_channels.is_empty() => Some(User::Rfcomm),
            _ if self.psms.contains_key(&psm) => Some(User::Program),
            _ => None,
        };
        let id = user.and_then(|user| self.add_channel(handle, psm, user, remote));
        let Some(id) = id else {
            self.signal(handle, code::CONNECTION_RESPONSE, identifier, &[0, remote, PSM_NOT_SUPPORTED, 0]);
            return;
        };
        let local = self.channels[&id].local;
        self.signal(handle, code::CONNECTION_RESPONSE, identifier, &[local, remote, 0, 0]);
        if configure {
            self.configure(id);
        }
    }

    /// Tells the other side how long payloads may be
    fn configure(&mut self, id: ChannelId) {
        let (link, remote, psm) = (self.channels[&id].link, self.channels[&id].remote, self.channels[&id].psm);
        let mtu = self.psms.get(&psm).copied().unwrap_or(OWN_MTU);
        let identifier = self.next_identifier(link);
        const MTU_OPTION: u16 = 0x0201;
        self.signal(link, code::CONFIGURE_REQUEST, identifier, &[remote, 0, MTU_OPTION, mtu]);
    }

    fn on_configure_request(&mut self, id: ChannelId, identifier: u8, flags: u16, mut options: &[u8]) {
        const UNACCEPTABLE: u16 = 1;
        const UNKNOWN: u16 = 3;
        let (mut result, mut answer) = (0, Vec::new());
        let mut mtu = None;
        while let [kind, length, rest @ ..] = options {
            let Some((value, after)) = rest.split_at_checked((*length).into()) else { break };
            options = after;
            match (kind & 0x7F, value) {
                (0x01, [low, high]) => mtu = Some(u16::from_le_bytes([*low, *high])),
                // Flush timeout and quality of service change nothing here
                (0x02 | 0x03, _) => {}
                // Only basic mode
                (0x04, [0, ..]) => {}
                (0x04, _) => {
                    result = UNACCEPTABLE;
                    answer = [&[0x04, 9][..], &[0; 9]].concat();
                }
                // Hints may be ignored
                _ if kind & 0x80 != 0 => {}
                _ => {
                    result = UNKNOWN;
                    answer = vec![*kind];
                }
            }
        }
        let Some(channel) = self.channels.get_mut(&id) else { return };
        if let Some(mtu) = mtu {
            channel.mtu = mtu.into();
        }
        let more = flags & 1;
        if result == 0 && more == 0 {
            channel.they_configured = true;
        }
        let (link, remote) = (channel.link, channel.remote);
        let mut data: Vec<u8> = [remote, more, result].iter().flat_map(|f| f.to_le_bytes()).collect();
        data.extend(answer);
        self.signal_bytes(link, code::CONFIGURE_RESPONSE, identifier, &data);
        self.configured(id);
    }

    /// The channel opens once both sides are configured
    fn configured(&mut self, id: ChannelId) {
        if !self.is_open(id) {
            return;
        }
        let Some(channel) = self.channels.get_mut(&id).filter(|c| !c.announced) else { return };
        channel.announced = true;
        let (ticket, handle, psm, user) = (channel.ticket.take(), channel.link, channel.psm, channel.user);
        let outgoing = channel.request.is_some();
        let Some(link) = self.link(handle) else { return };
        if let Some(ticket) = ticket {
            self.tickets.finish(ticket, Ok(Reply::Channel(id)));
        }
        match user {
            User::Program if !outgoing => self.tell(Event::ChannelOpened { link, channel: id, psm }),
            User::Rfcomm => self.multiplexer_opened(id, handle, outgoing),
            User::SdpClient => self.search(id),
            _ => {}
        }
    }

    fn on_le_signal(&mut self, handle: u16, payload: &[u8]) -> Option<()> {
        let mut r = Reader(payload);
        let (code, identifier, length) = (r.u8()?, r.u8()?, r.u16()?);
        let data = r.bytes(length.into())?;
        match code {
            code::PARAMETER_UPDATE_REQUEST if self.link(handle)?.outgoing => {
                self.signal(handle, code::PARAMETER_UPDATE_RESPONSE, identifier, &[0]);
                let mut r = Reader(data);
                // Shortest and longest interval, latency, timeout: as asked
                let parameters = [&handle.to_le_bytes(), r.bytes(8)?, &[0, 0, 0, 0][..]].concat();
                self.command(cmd::LE_CONNECTION_UPDATE, &parameters, Then::Nothing);
            }
            code::PARAMETER_UPDATE_RESPONSE => {}
            code::REJECT
            | code::DISCONNECTION_REQUEST
            | code::DISCONNECTION_RESPONSE
            | code::LE_CONNECTION_REQUEST
            | code::LE_CONNECTION_RESPONSE
            | code::CREDITS => self.on_le_channel_signal(handle, code, identifier, data)?,
            _ => self.signal(handle, code::REJECT, identifier, &[0]),
        }
        Some(())
    }
}
