//! Periodic advertising and broadcast isochronous groups, for the side that
//! listens: what an Auracast receiver needs (Core Vol 4 Part E, 7.8.67 to
//! 7.8.69, 7.8.106, 7.8.107).

use std::collections::BTreeMap;
use std::time::Duration;

use crate::hci::{command as cmd, le_event};
use crate::host::Then;
use crate::wire::Reader;
use crate::{Address, Event, Host};

/// The usual LE events, and those of periodic advertising and broadcasts
const EVENT_MASK: [u8; 8] = [0x7F, 0xF2, 0, 0x30, 0x02, 0, 0, 0];
/// Until a group that is no longer heard is lost, in 10 ms: the longest
const GROUP_TIMEOUT: [u8; 2] = [0x00, 0x40];

#[derive(Default)]
pub(crate) struct Broadcasts {
    /// Data of periodic advertising whose rest is still to come, by its
    /// synchronization
    partial: BTreeMap<u16, Vec<u8>>,
    /// The streams of the groups this host listens to
    streams: BTreeMap<u8, Vec<u16>>,
}

/// What a broadcaster tells of its isochronous group
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroupInfo {
    pub streams: u8,
    pub sub_events: u8,
    /// In 1.25 ms
    pub interval: u16,
    pub burst: u8,
    pub pre_transmission: u8,
    pub repetitions: u8,
    pub max_pdu: u16,
    /// In µs
    pub sdu_interval: u32,
    pub max_sdu: u16,
    pub phy: u8,
    pub framed: bool,
    pub encrypted: bool,
}

impl Host {
    /// Hears of periodic advertising and broadcasts from now on. The host
    /// then advertises with the commands of Bluetooth 5, too: a controller
    /// does not take both kinds.
    pub fn listen_to_broadcasts(&mut self) {
        self.command(cmd::LE_SET_EVENT_MASK, &EVENT_MASK, Then::Nothing);
        self.le.extended = true;
    }

    /// Looks for the periodic advertising of an advertising set. It is only
    /// found while the host scans, and comes as [`Event::TrainFound`].
    /// `timeout`: without a sign of it for so long, it is lost.
    pub fn find_train(&mut self, advertiser: Address, sid: u8, timeout: Duration) {
        let timeout = (timeout.as_millis() / 10) as u16;
        // No event is skipped, any kind of data
        let parameters = [&[0, sid][..], &advertiser.with_type(), &[0, 0], &timeout.to_le_bytes(), &[0]].concat();
        self.command(cmd::LE_PERIODIC_ADVERTISING_CREATE_SYNC, &parameters, Then::Nothing);
    }

    /// Gives up what [`Host::find_train`] began
    pub fn stop_finding_train(&mut self) {
        self.command(cmd::LE_PERIODIC_ADVERTISING_CREATE_SYNC_CANCEL, &[], Then::Nothing);
    }

    pub fn leave_train(&mut self, train: u16) {
        self.broadcasts.partial.remove(&train);
        self.command(cmd::LE_PERIODIC_ADVERTISING_TERMINATE_SYNC, &train.to_le_bytes(), Then::Nothing);
    }

    /// Listens to streams of the group that a train tells of, by their
    /// numbers. The outcome is [`Event::GroupUp`] or [`Event::GroupDown`].
    /// `group`: a number of the caller.
    pub fn join_group(&mut self, group: u8, train: u16, code: Option<[u8; 16]>, streams: &[u8]) {
        let encryption = [&[code.is_some().into()][..], &code.unwrap_or_default()].concat();
        let head = [&[group][..], &train.to_le_bytes(), &encryption].concat();
        // As many sub-events as the controller likes
        let parameters = [&head[..], &[0], &GROUP_TIMEOUT, &[streams.len() as u8], streams].concat();
        self.command(cmd::LE_BIG_CREATE_SYNC, &parameters, Then::Nothing);
    }

    /// Nothing tells of the end
    pub fn leave_group(&mut self, group: u8) {
        self.group_ended(group);
        self.command(cmd::LE_BIG_TERMINATE_SYNC, &[group], Then::Nothing);
    }

    fn group_ended(&mut self, group: u8) {
        for stream in self.broadcasts.streams.remove(&group).unwrap_or_default() {
            self.iso.forget(stream);
        }
    }

    pub(crate) fn on_broadcast_event(&mut self, code: u8, mut r: Reader<'_>) -> Option<()> {
        match code {
            le_event::PERIODIC_ADVERTISING_SYNC_ESTABLISHED => {
                let (status, train, sid) = (r.u8()?, r.u16()?, r.u8()?);
                let random = r.u8()? & 1 != 0;
                let advertiser = Address::from_wire(r.array()?, random);
                self.tell(if status == 0 {
                    Event::TrainFound { train, advertiser, sid }
                } else {
                    Event::TrainNotFound { reason: status }
                });
            }
            le_event::PERIODIC_ADVERTISING_REPORT => {
                let train = r.u16()?;
                let (_power, _rssi, _tone) = (r.u8()?, r.u8()?, r.u8()?);
                let (more, length) = (r.u8()? == 1, r.u8()?);
                let piece = r.bytes(length.into())?;
                let partial = self.broadcasts.partial.entry(train).or_default();
                partial.extend_from_slice(piece);
                if !more {
                    let data = std::mem::take(partial);
                    self.tell(Event::TrainData { train, data });
                }
            }
            le_event::PERIODIC_ADVERTISING_SYNC_LOST => {
                let train = r.u16()?;
                self.broadcasts.partial.remove(&train);
                self.tell(Event::TrainLost { train });
            }
            le_event::BIGINFO_ADVERTISING_REPORT => {
                let train = r.u16()?;
                let info = GroupInfo {
                    streams: r.u8()?,
                    sub_events: r.u8()?,
                    interval: r.u16()?,
                    burst: r.u8()?,
                    pre_transmission: r.u8()?,
                    repetitions: r.u8()?,
                    max_pdu: r.u16()?,
                    sdu_interval: r.u24()?,
                    max_sdu: r.u16()?,
                    phy: r.u8()?,
                    framed: r.u8()? != 0,
                    encrypted: r.u8()? != 0,
                };
                self.tell(Event::GroupTold { train, info });
            }
            le_event::BIG_SYNC_ESTABLISHED => {
                let (status, group) = (r.u8()?, r.u8()?);
                if status != 0 {
                    self.tell(Event::GroupDown { group, reason: status });
                    return Some(());
                }
                let _parameters = r.bytes(11)?;
                let count = r.u8()?;
                let streams = (0..count).map(|_| r.handle()).collect::<Option<Vec<_>>>()?;
                streams.iter().for_each(|&stream| self.iso.add(stream));
                self.broadcasts.streams.insert(group, streams.clone());
                self.tell(Event::GroupUp { group, streams });
            }
            _ => {
                let (group, reason) = (r.u8()?, r.u8()?);
                self.group_ended(group);
                self.tell(Event::GroupDown { group, reason });
            }
        }
        Some(())
    }
}
