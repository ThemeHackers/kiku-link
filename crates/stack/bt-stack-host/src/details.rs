//! What the controllers tell of a link, for the statistics, the link quality
//! view and the diagnostics

use std::time::Instant;

use bt_stack::{Detail, OPTIONAL_TIMEOUT};
use media_queue::stats::{LinkMode, RemoteFeatures, RemoteVersion, best_packet};

use crate::state::{Addr, Link, Shared};

/// Read Clock
const READ_CLOCK: u16 = 0x1407;

impl Shared {
    /// On the stack's thread
    pub(crate) fn on_detail(&self, addr: Addr, detail: &Detail) {
        match detail {
            Detail::Rssi(rssi) => {
                if self.update(|s| s.is_target(addr)) {
                    self.stats.with_radio(|r| r.rssi = *rssi);
                }
                return;
            }
            Detail::Channels { adaptive, map } => {
                // Adaptive hopping off: all of them
                let all = [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x7F];
                let answered = map.is_some();
                let read = map.filter(|_| *adaptive);
                let map = map.map(|m| if *adaptive { m } else { all });
                let in_use = map.map(|m| m.iter().map(|b| b.count_ones()).sum::<u32>());
                tracing::debug!("radio: AFH mode {}, {in_use:?} channels in use", u8::from(*adaptive));
                if self.update(|s| s.is_target(addr)) {
                    // Where the packets' tries tell which map is in force, that one
                    let shown = self.afh.by_tries().filter(|_| answered).or(map);
                    let in_use = shown.map(|m| m.iter().map(|b| b.count_ones()).sum::<u32>());
                    self.stats.with_radio(|r| (r.afh_in_use, r.afh_map) = (in_use, shown));
                    if answered && self.afh.on_map(addr, read.as_ref()) {
                        self.update(|s| s.afh_in_force = true);
                        self.changed.notify_all();
                    }
                }
                return;
            }
            _ => {}
        }
        let playing = self.update(|s| {
            let playing = s.streaming && s.is_target(addr);
            if let Some(l) = s.link(addr) {
                note(l, detail);
            }
            playing
        });
        log(detail, playing);
        self.publish_link();
    }

    pub(crate) fn on_command_missing(&self, opcode: u16, status: Option<u8>) {
        match status {
            Some(s) => {
                tracing::info!("link details: the controller does not support command 0x{opcode:04X} (0x{s:02X})");
            }
            None => tracing::warn!(
                "link details: no answer to command 0x{opcode:04X} in {} ms, not sent again",
                OPTIONAL_TIMEOUT.as_millis()
            ),
        }
        if opcode == READ_CLOCK {
            self.update(|s| s.clock_missing = true);
            self.publish_link();
        }
    }

    /// Counted from the start of the stream
    pub(crate) fn stream_starts(&self, addr: Addr) {
        self.update(|s| {
            if let Some(l) = s.link(addr) {
                l.role_changes = 0;
                l.details.sniff_entries = 0;
                l.details.failed_contacts_stream = 0;
            }
        });
        self.publish_link();
    }
}

fn note(l: &mut Link, detail: &Detail) {
    let d = &mut l.details;
    match *detail {
        Detail::Version { lmp, company, subversion } => {
            let version = RemoteVersion { lmp_version: lmp, company_id: company, lmp_subversion: subversion };
            d.remote_version = Some(version);
        }
        Detail::Features(f) => d.remote_features = Some(RemoteFeatures(f)),
        Detail::SupervisionTimeout(slots) => d.supervision_timeout_slots = slots,
        Detail::LinkQuality(q) => d.link_quality = q,
        Detail::FailedContacts(count) => {
            let now = Instant::now();
            let read = l.contacts_read.take();
            d.failed_contacts_per_second = None;
            if let Some(count) = count {
                // The counter starts over once a packet gets through
                let before = d.failed_contacts.unwrap_or(0);
                let rises = u64::from(count.checked_sub(before).unwrap_or(count));
                d.failed_contacts_stream += rises;
                let secs = read.map_or(0.0, |at| now.duration_since(at).as_secs_f64());
                d.failed_contacts_per_second = (secs > 0.0).then(|| rises as f64 / secs);
                l.contacts_read = Some(now);
            }
            d.failed_contacts = count;
        }
        // Units of 312.5 µs, in µs
        Detail::Clock(ticks) => {
            d.piconet_clock = ticks.map(|t| ((u64::from(t) * 625 / 2) as u32, Instant::now()));
        }
        Detail::Mode { mode, interval } => {
            let mode = LinkMode::from_hci(mode);
            let sniff = mode == Some(LinkMode::Sniff);
            d.sniff_entries += u32::from(sniff && d.mode != mode);
            d.mode = mode;
            d.sniff_interval_slots = sniff.then_some(interval);
        }
        Detail::Rssi(_)
        | Detail::Channels { .. }
        | Detail::StaysCentral(_)
        | Detail::ShortPoll(_)
        | Detail::PacketTypes(..) => {}
    }
}

fn log(detail: &Detail, playing: bool) {
    match *detail {
        Detail::Version { lmp, company, subversion } => tracing::info!(
            "remote controller of the device: company 0x{company:04X} ({}), LMP version {lmp}, subversion 0x{subversion:04X}",
            bt_chips::chips::company_name(company).unwrap_or("unknown")
        ),
        Detail::Features(raw) => {
            let f = RemoteFeatures(raw);
            tracing::info!(
                "remote features of the device: {raw:02X?} (EDR 2 Mbps {}, 3 Mbps {}, largest packet {})",
                f.edr_2m(),
                f.edr_3m(),
                best_packet(&f)
            );
        }
        Detail::SupervisionTimeout(slots) => tracing::debug!("link details: supervision timeout {slots:?} slots"),
        Detail::Mode { mode, interval } => {
            let mode = LinkMode::from_hci(mode);
            if playing {
                tracing::info!("mode change of the link: {mode:?}, interval {interval} slots");
            } else {
                tracing::debug!("mode change of the link: {mode:?}, interval {interval} slots");
            }
        }
        Detail::ShortPoll(0) => tracing::info!("link details: poll interval of 7.5 ms accepted"),
        Detail::ShortPoll(s) => tracing::info!("link details: short poll interval refused (0x{s:02X})"),
        Detail::PacketTypes(s, types) => {
            tracing::info!("ACL packet types of the link: 0x{types:04x} (status 0x{s:02X})")
        }
        Detail::StaysCentral(None) => tracing::info!("role switch to central: no answer within 1000 ms"),
        Detail::StaysCentral(Some(s)) => tracing::info!("role switch to central not taken (0x{s:02X})"),
        _ => {}
    }
}
