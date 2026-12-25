//! The driver's counters for GET_STATS. Counted at completion with relaxed
//! atomics: no lock, any IRQL, a few additions per transfer.

use core::sync::atomic::{AtomicU64, Ordering::Relaxed};

use driver_proto::check::{self, IsochPipe};
use driver_proto::{DriverStats, TransferStats};

use crate::status::{self, NtStatus};

/// What a transfer is counted as
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Control,
    PipeIn,
    PipeOut,
    IsochIn,
    IsochOut,
}

const KINDS: usize = 5;

#[derive(Debug, Default)]
struct Transfers {
    completed: AtomicU64,
    failed: AtomicU64,
    cancelled: AtomicU64,
    timed_out: AtomicU64,
    bytes: AtomicU64,
}

impl Transfers {
    fn read(&self) -> TransferStats {
        TransferStats {
            completed: self.completed.load(Relaxed),
            failed: self.failed.load(Relaxed),
            cancelled: self.cancelled.load(Relaxed),
            timed_out: self.timed_out.load(Relaxed),
            bytes: self.bytes.load(Relaxed),
        }
    }
}

/// Everything counted for one adapter. Valid when zeroed: nothing yet.
#[derive(Debug, Default)]
pub struct Stats {
    opens: AtomicU64,
    d0_entries: AtomicU64,
    d0_exits: AtomicU64,
    isoch_in_packets_failed: AtomicU64,
    isoch_out_packets_failed: AtomicU64,
    isoch_reads_lost: AtomicU64,
    isoch_gaps: AtomicU64,
    completion_max: AtomicU64,
    transfers: [Transfers; KINDS],
}

impl Stats {
    pub fn opened(&self) {
        self.opens.fetch_add(1, Relaxed);
    }

    pub fn d0_entry(&self) {
        self.d0_entries.fetch_add(1, Relaxed);
    }

    pub fn d0_exit(&self) {
        self.d0_exits.fetch_add(1, Relaxed);
    }

    /// A transfer that was sent completes with contract status `status` and
    /// `bytes` of data, `took` (100 ns units) after the USB stack returned it.
    /// Before the request completes, so an app that saw it complete finds it
    /// counted.
    pub fn transfer(&self, kind: Kind, status: NtStatus, bytes: usize, took: u64) {
        let t = &self.transfers[kind as usize];
        if status::succeeded(status) {
            t.completed.fetch_add(1, Relaxed);
            t.bytes.fetch_add(bytes as u64, Relaxed);
        } else {
            let ended = match status {
                status::CANCELLED => &t.cancelled,
                status::IO_TIMEOUT => &t.timed_out,
                _ => &t.failed,
            };
            ended.fetch_add(1, Relaxed);
        }
        // Mostly a plain read: a new longest time is rare
        if took > self.completion_max.load(Relaxed) {
            self.completion_max.fetch_max(took, Relaxed);
        }
    }

    /// The packets of an isochronous transfer that completes with `status`:
    /// `failed` of `packets` with an error. Those of a cancelled transfer or
    /// a removed adapter are not counted: nothing was lost on the way.
    pub fn packets(&self, read: bool, status: NtStatus, failed: u32, packets: u32) {
        if failed == 0 || !(status::succeeded(status) || status == status::ADAPTER_HARDWARE_ERROR) {
            return;
        }
        let failed = failed.min(packets);
        let counter = if read { &self.isoch_in_packets_failed } else { &self.isoch_out_packets_failed };
        counter.fetch_add(u64::from(failed), Relaxed);
        if read && failed == packets && status::succeeded(status) {
            self.isoch_reads_lost.fetch_add(1, Relaxed);
        }
    }

    pub fn isoch_gap(&self) {
        self.isoch_gaps.fetch_add(1, Relaxed);
    }

    /// GET_STATS' answer; the longest completion starts over
    pub fn answer(&self) -> DriverStats {
        let [control, pipe_in, pipe_out, isoch_in, isoch_out] = self.transfers.each_ref().map(Transfers::read);
        DriverStats {
            opens: self.opens.load(Relaxed),
            d0_entries: self.d0_entries.load(Relaxed),
            d0_exits: self.d0_exits.load(Relaxed),
            isoch_in_packets_failed: self.isoch_in_packets_failed.load(Relaxed),
            isoch_out_packets_failed: self.isoch_out_packets_failed.load(Relaxed),
            isoch_reads_lost: self.isoch_reads_lost.load(Relaxed),
            isoch_gaps: self.isoch_gaps.load(Relaxed),
            completion_max: self.completion_max.swap(0, Relaxed),
            control,
            pipe_in,
            pipe_out,
            isoch_in,
            isoch_out,
            ..Default::default()
        }
    }
}

/// Whether each transfer of a stream starts in the frame right after the
/// one before. The USB stack returns the frame an ASAP transfer started in
/// (_URB_ISOCH_TRANSFER::StartFrame).
///
/// Transfers of one pipe complete in order, one after the other. Should two
/// completions ever race, a gap is counted wrongly, nothing else.
/// Valid when zeroed: no transfer yet.
#[derive(Debug, Default)]
pub struct Timeline {
    /// [`KNOWN`] and the frame the next transfer starts in; 0: not known
    next: AtomicU64,
}

const KNOWN: u64 = 1 << 32;

impl Timeline {
    /// A transfer of `frames` frames is back, which started in frame
    /// `start`; None: it failed or was cancelled, so its start says nothing
    /// and it is taken to have used its frames. True: there was a gap
    /// before it.
    pub fn transfer(&self, start: Option<u32>, frames: u32) -> bool {
        let next = self.next.load(Relaxed);
        let expected = (next & KNOWN != 0).then_some(next as u32);
        let Some(began) = start.or(expected) else { return false };
        self.next.store(KNOWN | u64::from(began.wrapping_add(frames)), Relaxed);
        expected.is_some_and(|e| e != began)
    }
}

/// The frames (1 ms) a transfer of `packets` packets on `pipe` takes; None:
/// a polling period of more than a frame, for which Microsoft's docs do not
/// say how the stack counts
pub fn frames(packets: u32, pipe: &IsochPipe) -> Option<u32> {
    if pipe.high_speed && pipe.interval > 4 {
        return None;
    }
    Some(packets / check::packets_per_frame(pipe.high_speed, pipe.interval))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfers_are_counted_by_kind_and_end() {
        let s = Stats::default();
        assert_eq!(s.answer(), DriverStats::default());
        s.transfer(Kind::PipeIn, status::SUCCESS, 100, 7);
        s.transfer(Kind::PipeIn, status::SUCCESS, 0, 3);
        // The bytes of a transfer that did not complete never reach the app
        s.transfer(Kind::PipeIn, status::CANCELLED, 55, 0);
        s.transfer(Kind::PipeOut, status::IO_TIMEOUT, 55, 0);
        for st in [status::UNSUCCESSFUL, status::DEVICE_NOT_CONNECTED, status::ADAPTER_HARDWARE_ERROR] {
            s.transfer(Kind::Control, st, 55, 0);
        }
        s.transfer(Kind::IsochIn, status::SUCCESS, 51, 0);
        s.transfer(Kind::IsochOut, status::SUCCESS, 60, 0);
        let a = s.answer();
        assert_eq!(a.pipe_in, TransferStats { completed: 2, cancelled: 1, bytes: 100, ..Default::default() });
        assert_eq!(a.pipe_out, TransferStats { timed_out: 1, ..Default::default() });
        assert_eq!(a.control, TransferStats { failed: 3, ..Default::default() });
        assert_eq!((a.isoch_in.bytes, a.isoch_out.bytes), (51, 60));
        assert_eq!(a.completion_max, 7);
        // Counters stay, the longest completion starts over
        assert_eq!(s.answer(), DriverStats { completion_max: 0, ..a });
    }

    #[test]
    fn opens_and_power_changes() {
        let s = Stats::default();
        s.d0_entry();
        s.opened();
        s.opened();
        s.d0_exit();
        s.d0_entry();
        let a = s.answer();
        assert_eq!((a.opens, a.d0_entries, a.d0_exits), (2, 2, 1));
    }

    #[test]
    fn failed_packets_of_transfers_that_ran() {
        let s = Stats::default();
        s.packets(true, status::SUCCESS, 0, 3);
        s.packets(true, status::SUCCESS, 1, 3);
        s.packets(true, status::SUCCESS, 3, 3);
        // An error count of the USB stack is never believed beyond the packets
        s.packets(false, status::ADAPTER_HARDWARE_ERROR, u32::MAX, 16);
        for st in [status::CANCELLED, status::DEVICE_NOT_CONNECTED] {
            s.packets(true, st, 3, 3);
            s.packets(false, st, 16, 16);
        }
        let a = s.answer();
        assert_eq!((a.isoch_in_packets_failed, a.isoch_out_packets_failed, a.isoch_reads_lost), (4, 16, 1));
    }

    #[test]
    fn gaps_in_a_stream() {
        let t = Timeline::default();
        // The first transfer starts wherever it does
        assert!(!t.transfer(Some(1000), 3));
        assert!(!t.transfer(Some(1003), 3));
        assert!(t.transfer(Some(1010), 3));
        assert!(!t.transfer(Some(1013), 3));
        // A failed transfer used its frames
        assert!(!t.transfer(None, 3));
        assert!(!t.transfer(Some(1019), 3));
        // Restarted behind the frame counter's wrap
        assert!(t.transfer(Some(u32::MAX - 1), 3));
        assert!(!t.transfer(Some(1), 3));
        // Nothing known yet: a failure first, then a start
        let t = Timeline::default();
        assert!(!t.transfer(None, 3));
        assert!(!t.transfer(Some(0), 3));
        assert!(!t.transfer(Some(3), 3));
    }

    #[test]
    fn frames_by_speed_and_interval() {
        let pipe = |high_speed, interval| IsochPipe { is_in: true, bytes_per_interval: 17, high_speed, interval };
        assert_eq!(frames(3, &pipe(false, 1)), Some(3));
        assert_eq!(frames(24, &pipe(true, 1)), Some(3));
        assert_eq!(frames(4, &pipe(true, 3)), Some(2));
        assert_eq!(frames(3, &pipe(true, 4)), Some(3));
        assert_eq!(frames(3, &pipe(true, 5)), None);
    }
}
