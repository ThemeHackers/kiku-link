//! L2CAP channels over LE: opened with one request, and with credits for the
//! packets the other side may send (Core Vol 3 Part A, 3.4, 4.22 to 4.24 and
//! 10.1).

use std::collections::VecDeque;

use crate::l2cap::{ChannelId, code};
use crate::wire::Reader;
use crate::{Event, Failure, Host, Reply, Ticket};

/// What one side of a channel takes
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeChannelLimits {
    /// The longest SDU, what the user sends in one piece
    pub mtu: u16,
    /// The longest packet that a part of it comes in
    pub mps: u16,
    /// How many packets may be under way
    pub credits: u16,
}

pub(crate) struct LeChannel {
    link: u16,
    /// The CID on this side and on the other (0: not known yet)
    local: u16,
    remote: u16,
    ours: LeChannelLimits,
    /// Its credits are those left for this side
    theirs: LeChannelLimits,
    /// Packets the other side may still send
    credits_given: u16,
    waiting: VecDeque<Vec<u8>>,
    /// The SDU that comes in: its length and what is there of it
    partial: Option<(usize, Vec<u8>)>,
    /// The identifier of our request to open it, until it is answered
    request: Option<u8>,
    ticket: Option<Ticket>,
    closing: bool,
}

mod result {
    pub const PSM_NOT_SUPPORTED: u16 = 0x0002;
    pub const INVALID_SOURCE: u16 = 0x0009;
    pub const UNACCEPTABLE_PARAMETERS: u16 = 0x000B;
}

/// The least that both the MTU and the MPS have to be
const LEAST: u16 = 23;
const DYNAMIC: std::ops::RangeInclusive<u16> = 0x0040..=0x007F;

impl Host {
    /// Lets the central or peripheral of an LE link open channels to a PSM.
    /// They come as [`Event::ChannelOpened`], like those of BR/EDR.
    pub fn listen_le(&mut self, psm: u16, limits: LeChannelLimits) {
        self.le.psms.insert(psm, limits);
    }

    /// Opens a channel; the result is a [`Reply::Channel`]
    pub fn open_le_channel(&mut self, link: u16, psm: u16, limits: LeChannelLimits) -> Ticket {
        let ticket = self.tickets.new_ticket();
        let nothing = LeChannelLimits { mtu: 0, mps: 0, credits: 0 };
        let Some(id) = self.add_le_channel(link, 0, limits, nothing) else {
            self.fail(ticket, Failure::LinkDown);
            return ticket;
        };
        let request = self.next_identifier(link);
        let channel = self.le_channels.get_mut(&id).expect("just added");
        (channel.ticket, channel.request) = (Some(ticket), Some(request));
        let fields = [psm, channel.local, limits.mtu, limits.mps, limits.credits];
        self.signal(link, code::LE_CONNECTION_REQUEST, request, &fields);
        ticket
    }

    fn add_le_channel(
        &mut self,
        link: u16,
        remote: u16,
        ours: LeChannelLimits,
        theirs: LeChannelLimits,
    ) -> Option<ChannelId> {
        self.links.get(&link).filter(|l| l.link.le)?;
        let used = |cid: &u16| self.le_channels.values().any(|c| c.link == link && c.local == *cid);
        let local = DYNAMIC.into_iter().find(|cid| !used(cid))?;
        let id = ChannelId(self.new_id());
        let channel = LeChannel {
            link,
            local,
            remote,
            ours,
            theirs,
            credits_given: ours.credits,
            waiting: VecDeque::new(),
            partial: None,
            request: None,
            ticket: None,
            closing: false,
        };
        self.le_channels.insert(id, channel);
        Some(id)
    }

    pub(crate) fn le_channel_is_open(&self, id: ChannelId) -> bool {
        self.le_channels.get(&id).is_some_and(|c| c.remote != 0 && !c.closing)
    }

    pub(crate) fn le_channel_mtu(&self, id: ChannelId) -> usize {
        self.le_channels.get(&id).map_or(0, |c| c.theirs.mtu.into())
    }

    /// Sends an SDU in as many packets as it takes, once there are credits
    pub(crate) fn send_sdu(&mut self, id: ChannelId, sdu: &[u8]) {
        let Some(channel) = self.le_channels.get_mut(&id).filter(|c| c.remote != 0 && !c.closing) else { return };
        let whole = [&(sdu.len() as u16).to_le_bytes(), sdu].concat();
        channel.waiting.extend(whole.chunks(channel.theirs.mps.into()).map(<[u8]>::to_vec));
        self.use_credits(id);
    }

    fn use_credits(&mut self, id: ChannelId) {
        while let Some(channel) = self.le_channels.get_mut(&id).filter(|c| c.theirs.credits > 0) {
            let Some(packet) = channel.waiting.pop_front() else { return };
            channel.theirs.credits -= 1;
            let (link, remote) = (channel.link, channel.remote);
            self.send_frame(link, remote, &packet);
        }
    }

    pub(crate) fn close_le_channel(&mut self, id: ChannelId) -> Ticket {
        let ticket = self.tickets.new_ticket();
        let Some(channel) = self.le_channels.get_mut(&id).filter(|c| c.remote != 0) else {
            self.fail(ticket, Failure::Closed);
            return ticket;
        };
        channel.closing = true;
        channel.ticket = Some(ticket);
        let (link, remote, local) = (channel.link, channel.remote, channel.local);
        let identifier = self.next_identifier(link);
        self.signal(link, code::DISCONNECTION_REQUEST, identifier, &[remote, local]);
        ticket
    }

    /// The link of these channels is gone
    pub(crate) fn le_channels_lost(&mut self, link: u16) {
        let lost: Vec<ChannelId> = self.le_channels.iter().filter(|(_, c)| c.link == link).map(|(id, _)| *id).collect();
        for id in lost {
            self.le_channel_ended(id, Failure::LinkDown);
        }
    }

    fn le_channel_ended(&mut self, id: ChannelId, why: Failure) {
        let Some(channel) = self.le_channels.remove(&id) else { return };
        if let Some(ticket) = channel.ticket {
            self.tickets.finish(ticket, if channel.closing { Ok(Reply::Done) } else { Err(why) });
        }
        if channel.remote != 0 {
            self.tell(Event::ChannelClosed { channel: id });
        }
    }

    fn le_channel(&self, link: u16, is: impl Fn(&LeChannel) -> bool) -> Option<ChannelId> {
        self.le_channels.iter().find(|(_, c)| c.link == link && is(c)).map(|(id, _)| *id)
    }

    /// The signals about these channels. None: the signal is cut short, or
    /// about none there is
    pub(crate) fn on_le_channel_signal(&mut self, link: u16, code: u8, identifier: u8, data: &[u8]) -> Option<()> {
        let mut r = Reader(data);
        match code {
            code::LE_CONNECTION_REQUEST => {
                let (psm, remote) = (r.u16()?, r.u16()?);
                let theirs = LeChannelLimits { mtu: r.u16()?, mps: r.u16()?, credits: r.u16()? };
                let refused = if theirs.mtu < LEAST || theirs.mps < LEAST {
                    Some(result::UNACCEPTABLE_PARAMETERS)
                } else if remote < *DYNAMIC.start() || self.le_channel(link, |c| c.remote == remote).is_some() {
                    Some(result::INVALID_SOURCE)
                } else if !self.le.psms.contains_key(&psm) {
                    Some(result::PSM_NOT_SUPPORTED)
                } else {
                    None
                };
                if let Some(result) = refused {
                    self.signal(link, code::LE_CONNECTION_RESPONSE, identifier, &[0, 0, 0, 0, result]);
                    return Some(());
                }
                let ours = self.le.psms[&psm];
                let id = self.add_le_channel(link, remote, ours, theirs)?;
                let fields = [self.le_channels[&id].local, ours.mtu, ours.mps, ours.credits, 0];
                self.signal(link, code::LE_CONNECTION_RESPONSE, identifier, &fields);
                self.tell(Event::ChannelOpened { link: self.link(link)?, channel: id, psm });
            }
            code::LE_CONNECTION_RESPONSE => {
                let remote = r.u16()?;
                let theirs = LeChannelLimits { mtu: r.u16()?, mps: r.u16()?, credits: r.u16()? };
                let result = r.u16()?;
                let id = self.le_channel(link, |c| c.request == Some(identifier))?;
                if result != 0 {
                    self.le_channel_ended(id, Failure::ChannelRefused(result));
                    return Some(());
                }
                let channel = self.le_channels.get_mut(&id)?;
                (channel.remote, channel.theirs, channel.request) = (remote, theirs, None);
                if let Some(ticket) = channel.ticket.take() {
                    self.tickets.finish(ticket, Ok(Reply::Channel(id)));
                }
            }
            code::CREDITS => {
                let (remote, more) = (r.u16()?, r.u16()?);
                let id = self.le_channel(link, |c| c.remote == remote)?;
                let credits = &mut self.le_channels.get_mut(&id)?.theirs.credits;
                match credits.checked_add(more) {
                    Some(sum) if more != 0 => *credits = sum,
                    // More than there may be, or none: the channel ends (10.1)
                    _ => {
                        let ticket = self.close_le_channel(id);
                        self.forget(ticket);
                    }
                }
                self.use_credits(id);
            }
            code::DISCONNECTION_REQUEST => {
                let (local, remote) = (r.u16()?, r.u16()?);
                let id = self.le_channel(link, |c| c.local == local && c.remote == remote)?;
                self.signal(link, code::DISCONNECTION_RESPONSE, identifier, &[local, remote]);
                self.le_channel_ended(id, Failure::Closed);
            }
            code::DISCONNECTION_RESPONSE => {
                let (_remote, local) = (r.u16()?, r.u16()?);
                let id = self.le_channel(link, |c| c.local == local)?;
                self.le_channel_ended(id, Failure::Closed);
            }
            // Of a request to open one: the other side has no such channels
            code::REJECT => {
                let id = self.le_channel(link, |c| c.request == Some(identifier))?;
                self.le_channel_ended(id, Failure::Other("the other side did not understand the request".into()));
            }
            _ => return None,
        }
        Some(())
    }

    pub(crate) fn on_le_packet(&mut self, link: u16, cid: u16, packet: &[u8]) {
        let Some(id) = self.le_channel(link, |c| c.local == cid) else { return };
        let Some(channel) = self.le_channels.get_mut(&id).filter(|c| !c.closing) else { return };
        let mut fits = channel.credits_given > 0 && packet.len() <= channel.ours.mps.into();
        channel.credits_given = channel.credits_given.saturating_sub(1);
        // The first packet of an SDU starts with its length
        let (length, mut sdu, part) = match channel.partial.take() {
            Some((length, sdu)) => (length, sdu, packet),
            None => {
                let mut r = Reader(packet);
                (r.u16().unwrap_or(u16::MAX).into(), Vec::new(), r.rest())
            }
        };
        sdu.extend_from_slice(part);
        fits &= length <= channel.ours.mtu.into() && sdu.len() <= length;
        if !fits {
            // The other side does not keep to what was agreed (3.4.3)
            self.tell(Event::Problem("a packet that is too long, or one without a credit".into()));
            let ticket = self.close_le_channel(id);
            self.forget(ticket);
            return;
        }
        let whole = if sdu.len() == length {
            Some(sdu)
        } else {
            channel.partial = Some((length, sdu));
            None
        };
        // As many credits as at the start, given back when half are used
        let used = channel.ours.credits - channel.credits_given;
        if used * 2 >= channel.ours.credits {
            channel.credits_given = channel.ours.credits;
            let local = channel.local;
            let identifier = self.next_identifier(link);
            self.signal(link, code::CREDITS, identifier, &[local, used]);
        }
        if let Some(data) = whole {
            self.tell(Event::ChannelData { channel: id, data });
        }
    }
}
