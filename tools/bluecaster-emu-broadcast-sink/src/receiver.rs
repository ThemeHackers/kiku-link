//! An Auracast receiver: it looks for a broadcast, reads what it tells of
//! itself, and listens to its streams. What happens is told in lines, which
//! the tests look for.
//!
//! Left alone, it follows the first broadcast it finds, or the first one
//! whose name ends as it was told. An assisted one waits until an assistant
//! names the broadcast and the streams (`scan_service.rs`).

use std::collections::BTreeSet;
use std::time::Duration;

use bluecaster_emu_host::data::{self, FLAGS};
use bluecaster_emu_host::hci::error_name;
use bluecaster_emu_host::runtime::Application;
use bluecaster_emu_host::{Address, Advertising, Event, Extended, GroupInfo, Host, IsoDirection, OwnAddress};

use crate::announcement::{Announcement, Base};
use crate::scan_service::{self, Operation, Refusal, SOURCE_ID, ScanService, Source, Wish, wants};

const DISCOVERABLE: u8 = 0x06;
const SERVICE_DATA: u8 = 0x16;
/// The broadcaster is gone if nothing was heard of it for so long
const LOST_AFTER: Duration = Duration::from_secs(1);
/// This host's number for the one group it listens to
const GROUP: u8 = 1;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Description {
    pub name: String,
    /// Only a broadcast whose name ends so
    pub follows: Option<String>,
    /// The Broadcast_Code
    pub code: Option<[u8; 16]>,
    /// An assistant says what to play
    pub assisted: bool,
    /// Of the SDU with this sequence number, a digest is told: the same
    /// audio has the same one
    pub digest_of: u16,
}

/// The broadcast it follows
struct Following {
    /// Its periodic advertising, once that is found
    train: Option<u16>,
    /// The BASE as it came, to see that it changes
    raw: Option<Vec<u8>>,
    base: Option<Base>,
    info: Option<GroupInfo>,
    /// It asked for the streams
    joining: bool,
    streams: Vec<Heard>,
}

/// A stream that plays
struct Heard {
    handle: u16,
    index: u8,
    count: u32,
    lengths: BTreeSet<usize>,
    first: Option<u16>,
    last: Option<u16>,
    /// How often the sequence number jumped
    gaps: u32,
}

impl Heard {
    fn take(&mut self, sequence: u16, sdu: &[u8]) {
        self.count += 1;
        self.lengths.insert(sdu.len());
        if self.last.is_some_and(|last| sequence != last.wrapping_add(1)) {
            self.gaps += 1;
        }
        self.first.get_or_insert(sequence);
        self.last = Some(sequence);
    }

    /// `early`: this many are not counted
    fn text(&self, early: u32) -> String {
        let lengths = self.lengths.iter().map(usize::to_string).collect::<Vec<_>>().join("/");
        let gaps = if self.gaps > 0 { format!(" ({} sequence gaps)", self.gaps) } else { String::new() };
        format!("BIS {}: {} SDUs of {lengths} octets{gaps}", self.index, self.count.saturating_sub(early))
    }
}

/// FNV-1a: enough to tell the audio of two streams apart
fn digest(data: &[u8]) -> u64 {
    data.iter().fold(0xCBF2_9CE4_8422_2325, |hash, &b| (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01B3))
}

pub struct Receiver {
    description: Description,
    following: Option<Following>,
    /// What the assistant asked for
    service: Option<ScanService>,
    source: Option<Source>,
    wish: Wish,
}

impl Receiver {
    pub fn new(description: Description) -> Receiver {
        Receiver { description, following: None, service: None, source: None, wish: Wish::default() }
    }

    fn say(&self, text: &str) {
        println!("{}: {text}", self.description.name);
    }

    fn problem(&self, text: &str) {
        self.say(&format!("problem: {text}"));
    }

    pub fn turn_on(&mut self, host: &mut Host) {
        host.listen_to_broadcasts();
        if self.description.assisted {
            self.service = Some(ScanService::offer(host));
            self.advertise(host);
            self.say("waiting for an assistant");
        } else {
            self.scan(host, true);
            self.say("scanning for broadcasts");
        }
    }

    fn advertise(&self, host: &mut Host) {
        let service = data::field(SERVICE_DATA, &scan_service::UUID.to_le_bytes());
        let data = [data::field(FLAGS, &[DISCOVERABLE]), service].concat();
        let scan_response = data::field(data::NAME, self.description.name.as_bytes());
        host.start_advertising(&Advertising { own: OwnAddress::Public, data, scan_response });
    }

    fn scan(&self, host: &mut Host, on: bool) {
        let ticket = host.set_scanning(on, false);
        host.forget(ticket);
    }

    // --- The broadcast

    /// Whether this is the one to play
    fn looks_for(&self, advertiser: Address, sid: u8, announcement: &Announcement) -> bool {
        if self.description.assisted {
            let named = |s: &Source| s.advertiser == advertiser && s.sid == sid && self.wish.train != 0;
            return self.source.as_ref().is_some_and(named);
        }
        let ending = self.description.follows.as_deref().unwrap_or_default();
        announcement.name.as_deref().unwrap_or_default().ends_with(ending)
    }

    fn on_advertisement(
        &mut self,
        host: &mut Host,
        advertiser: Address,
        connectable: bool,
        extended: Option<Extended>,
        data: &[u8],
    ) {
        if self.following.is_some() {
            return;
        }
        let announcement = match Announcement::read(data) {
            Ok(Some(announcement)) => announcement,
            Ok(None) => return,
            Err(e) => return self.problem(&e),
        };
        let sid = extended.map_or(0xFF, |e| e.sid);
        if !self.looks_for(advertiser, sid, &announcement) {
            return;
        }
        if connectable || extended.is_none_or(|e| e.scannable) {
            self.problem("the broadcast is advertised connectable, scannable or with legacy PDUs");
        }
        self.say(&format!(
            "broadcast from {advertiser} SID {sid}: Broadcast ID 0x{:06X}, Broadcast Name \"{}\"",
            announcement.broadcast_id,
            announcement.name.as_deref().unwrap_or_default()
        ));
        if let Some(features) = announcement.features {
            let metadata = &announcement.metadata;
            self.say(&format!("Public Broadcast Announcement: features 0x{features:02X}, metadata {metadata}"));
        }
        announcement.wrong.iter().for_each(|wrong| self.problem(wrong));
        if self.source.is_some_and(|s| s.broadcast_id != announcement.broadcast_id) {
            self.problem("the assistant named another Broadcast ID");
        }
        self.following =
            Some(Following { train: None, raw: None, base: None, info: None, joining: false, streams: Vec::new() });
        host.find_train(advertiser, sid, LOST_AFTER);
    }

    fn on_train_found(&mut self, host: &mut Host, train: u16) {
        match &mut self.following {
            Some(following) if following.train.is_none() => {
                following.train = Some(train);
                self.scan(host, false);
                self.say("periodic advertising sync established");
                self.tell_state(host);
            }
            // The assistant changed its mind meanwhile
            _ => host.leave_train(train),
        }
    }

    /// The broadcast with this periodic advertising
    fn of_train(&mut self, train: u16) -> Option<&mut Following> {
        self.following.as_mut().filter(|f| f.train == Some(train))
    }

    fn on_train_data(&mut self, host: &mut Host, train: u16, data: &[u8]) {
        let Some(following) = self.of_train(train) else { return };
        let raw = match Base::find(data) {
            Ok(Some(raw)) => raw,
            Ok(None) if following.raw.is_some() => return,
            Ok(None) => {
                following.raw = Some(Vec::new());
                return self.problem("periodic advertising data without a BASE");
            }
            Err(e) => return self.problem(&e),
        };
        if following.raw.as_ref() == Some(&raw) {
            return;
        }
        following.raw = Some(raw.clone());
        match Base::read(&raw) {
            Ok(base) => {
                let lines = base.lines();
                following.base = Some(base);
                lines.iter().for_each(|line| self.say(line));
                self.join(host);
            }
            Err(e) => self.problem(&e),
        }
    }

    fn on_group_told(&mut self, host: &mut Host, train: u16, info: GroupInfo) {
        let Some(following) = self.of_train(train) else { return };
        if following.info.replace(info).is_none() {
            self.say(&format!(
                "BIGInfo: {} BIS, NSE {}, ISO interval {} us, BN {}, PTO {}, IRC {}, max PDU {}, SDU interval {} us, \
                 max SDU {}, PHY {}M, {}, {}",
                info.streams,
                info.sub_events,
                u32::from(info.interval) * 1250,
                info.burst,
                info.pre_transmission,
                info.repetitions,
                info.max_pdu,
                info.sdu_interval,
                info.max_sdu,
                info.phy,
                if info.framed { "framed" } else { "unframed" },
                if info.encrypted { "encrypted" } else { "open" }
            ));
        }
        self.join(host);
    }

    /// The streams to play, with their numbers
    fn wanted(&self, base: &Base) -> Vec<u8> {
        let subgroups = base.subgroups.iter().enumerate();
        let mask = |i: usize| self.wish.masks.get(i).copied().unwrap_or(0);
        let of_subgroup = |(i, subgroup): (usize, &crate::announcement::Subgroup)| {
            let all = subgroup.streams.iter().map(|stream| stream.index);
            all.filter(|&index| !self.description.assisted || wants(mask(i), index)).collect::<Vec<_>>()
        };
        subgroups.flat_map(of_subgroup).collect()
    }

    /// Listens once it knows the BASE and the group
    fn join(&mut self, host: &mut Host) {
        let Some(Following { train: Some(train), base: Some(base), info: Some(_), joining: false, .. }) =
            &self.following
        else {
            return;
        };
        let (train, wanted) = (*train, self.wanted(base));
        if wanted.is_empty() {
            return;
        }
        host.join_group(GROUP, train, self.description.code, &wanted);
        let following = self.following.as_mut().expect("it follows one");
        following.joining = true;
    }

    fn on_group_up(&mut self, host: &mut Host, streams: &[u16]) {
        let Some(base) = self.following.as_ref().filter(|f| f.joining).and_then(|f| f.base.as_ref()) else { return };
        let wanted = self.wanted(base);
        let heard = |(&handle, index): (&u16, u8)| Heard {
            handle,
            index,
            count: 0,
            lengths: BTreeSet::new(),
            first: None,
            last: None,
            gaps: 0,
        };
        let heard: Vec<Heard> = streams.iter().zip(wanted).map(heard).collect();
        let shown: Vec<_> = heard.iter().map(|h| format!("BIS {} -> 0x{:04X}", h.index, h.handle)).collect();
        self.say(&format!("BIG sync established: {}", shown.join(", ")));
        for &stream in streams {
            host.open_data_path(stream, IsoDirection::Receive);
        }
        if let Some(following) = &mut self.following {
            following.streams = heard;
        }
        self.tell_state(host);
    }

    fn on_group_down(&mut self, host: &mut Host, reason: u8) {
        let Some(following) = self.following.as_mut().filter(|f| f.joining) else { return };
        let streams = std::mem::take(&mut following.streams);
        if streams.is_empty() {
            return self.say(&format!("BIG sync failed: {} (0x{reason:02X})", error_name(reason)));
        }
        self.say(&format!("BIG sync lost (reason 0x{reason:02X}): {}", counts(&streams)));
        self.tell_state(host);
    }

    fn on_sdu(&mut self, stream: u16, sequence: u16, data: &[u8]) {
        let digest_of = self.description.digest_of;
        let streams = self.following.iter_mut().flat_map(|f| &mut f.streams);
        let Some(heard) = streams.into_iter().find(|h| h.handle == stream) else { return };
        heard.take(sequence, data);
        if sequence == digest_of {
            let index = heard.index;
            self.say(&format!("BIS {index}: SDU {sequence}: {:016x}", digest(data)));
        }
    }

    // --- The assistant

    fn on_control_point(&mut self, host: &mut Host, from: Address, value: &[u8]) -> Result<(), Refusal> {
        let Some(operation) = Operation::read(value) else {
            self.problem(&format!("the assistant wrote {value:02X?}"));
            return Err(Refusal::OpcodeNotSupported);
        };
        self.say(&format!("{from} wrote {}", operation.text()));
        match operation {
            Operation::Scan(_) => return Ok(()),
            Operation::Add(source, wish) => {
                if self.source.is_some() {
                    self.problem("Add Source while there is a source");
                }
                (self.source, self.wish) = (Some(source), wish);
            }
            Operation::Modify(id, _) | Operation::Remove(id) if id != SOURCE_ID || self.source.is_none() => {
                return Err(Refusal::InvalidSourceId);
            }
            Operation::Modify(_, wish) => self.wish = wish,
            Operation::Remove(_) => {
                if self.wish.train != 0 {
                    self.problem("Remove Source while the receiver is to follow it");
                }
                (self.source, self.wish) = (None, Wish::default());
            }
        }
        self.leave(host);
        if self.source.is_some() && self.wish.train != 0 {
            self.scan(host, true);
        }
        self.tell_state(host);
        Ok(())
    }

    /// Follows no broadcast any more
    fn leave(&mut self, host: &mut Host) {
        self.scan(host, false);
        let Some(following) = self.following.take() else { return };
        if !following.streams.is_empty() {
            self.say(&format!("playing ended: {}", counts(&following.streams)));
        }
        if following.joining {
            host.leave_group(GROUP);
        }
        match following.train {
            Some(train) => host.leave_train(train),
            None => host.stop_finding_train(),
        }
    }

    fn tell_state(&self, host: &mut Host) {
        let Some(service) = &self.service else { return };
        let following = self.following.as_ref();
        let playing: Vec<u8> = following.iter().flat_map(|f| &f.streams).map(|h| h.index).collect();
        let synced = following.is_some_and(|f| f.train.is_some());
        service.tell(host, self.source.as_ref(), &self.wish, synced, &playing);
    }
}

/// From the first SDU that all of them got. Their data paths open one after
/// the other, and SDUs that come meanwhile reach only those that are open.
fn counts(streams: &[Heard]) -> String {
    let since = |from: u16, first: u16| u32::from(first.wrapping_sub(from));
    let early = |h: &Heard| {
        let ahead = streams.iter().filter_map(|other| Some(since(h.first?, other.first?)));
        // The others may have started before it, too
        ahead.filter(|&n| n < u32::from(u16::MAX / 2)).max().unwrap_or(0)
    };
    streams.iter().map(|h| h.text(early(h))).collect::<Vec<_>>().join(", ")
}

impl Application for Receiver {
    fn on_event(&mut self, host: &mut Host, event: Event) {
        match event {
            Event::Advertisement { address, connectable, data, extended, .. } => {
                self.on_advertisement(host, address, connectable, extended, &data);
            }
            Event::TrainFound { train, .. } => self.on_train_found(host, train),
            Event::TrainData { train, data } => self.on_train_data(host, train, &data),
            Event::GroupTold { train, info } => self.on_group_told(host, train, info),
            Event::TrainLost { train } => {
                if let Some(following) = self.of_train(train) {
                    following.train = None;
                    self.say("periodic advertising sync lost");
                    self.tell_state(host);
                }
            }
            Event::GroupUp { streams, .. } => self.on_group_up(host, &streams),
            Event::GroupDown { reason, .. } => self.on_group_down(host, reason),
            Event::IsoData { stream, sequence, data } => self.on_sdu(stream, sequence, &data),
            Event::Connected(link) => self.say(&format!("assistant {} connected", link.address)),
            Event::Disconnected { link, .. } => {
                self.say(&format!("assistant {} disconnected", link.address));
                self.advertise(host);
            }
            Event::WriteAsked { link, handle, value }
                if self.service.as_ref().is_some_and(|s| s.control_point == handle) =>
            {
                let result = self.on_control_point(host, link.address, &value);
                host.answer_write(link.handle, handle, result.map_err(|refusal| refusal as u8));
            }
            Event::PairingFailed { reason, .. } => self.problem(&format!("pairing failed: {reason}")),
            Event::Problem(text) => self.problem(&text),
            _ => {}
        }
    }

    fn on_lost(&mut self, why: &str) {
        self.say(why);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heard(index: u8) -> Heard {
        Heard { handle: 1, index, count: 0, lengths: BTreeSet::new(), first: None, last: None, gaps: 0 }
    }

    #[test]
    fn gaps_and_lengths_are_counted() {
        let mut heard = heard(2);
        for sequence in [65534, 65535, 0, 1] {
            heard.take(sequence, &[0; 120]);
        }
        assert_eq!(heard.text(0), "BIS 2: 4 SDUs of 120 octets");
        heard.take(3, &[0; 60]);
        assert_eq!(heard.text(0), "BIS 2: 5 SDUs of 60/120 octets (1 sequence gaps)");
    }

    #[test]
    fn a_stream_that_opened_first_is_not_ahead() {
        let mut streams = [heard(1), heard(2), heard(3)];
        for (i, from) in [(0, 0u16), (1, 1), (2, 2)] {
            (from..6).for_each(|n| streams[i].take(65534u16.wrapping_add(n), &[0; 40]));
        }
        assert_eq!(
            counts(&streams),
            "BIS 1: 4 SDUs of 40 octets, BIS 2: 4 SDUs of 40 octets, BIS 3: 4 SDUs of 40 octets"
        );
        // One that lost its last ones differs, and so does one without any
        streams[1].count -= 1;
        assert!(counts(&streams).contains("BIS 2: 3 SDUs"));
        streams[1] = heard(2);
        assert!(counts(&streams).contains("BIS 2: 0 SDUs"));
    }

    #[test]
    fn digests_differ() {
        // Test vectors of FNV-1a
        assert_eq!((digest(b""), digest(b"a")), (0xCBF2_9CE4_8422_2325, 0xAF63_DC4C_8601_EC8C));
    }
}
