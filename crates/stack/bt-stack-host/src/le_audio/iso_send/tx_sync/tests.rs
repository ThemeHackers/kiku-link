use super::*;

fn sample(seq: u16, stamp: u32) -> Sample {
    Sample { handle: 0x0042, seq, stamp, offset: 0 }
}

#[test]
fn accounts_for_different_sample_sequences() {
    let a = sample(105, 1_050_000);
    let b = Sample { handle: 0x0043, ..sample(100, 1_000_000) };
    assert_eq!(estimate(a, b, 10_000, 10_000), Some(0));
    let late = Sample { stamp: 1_080_000, ..a };
    assert_eq!(estimate(late, b, 10_000, 10_000), Some(30_000));
    assert_eq!(estimate(b, late, 10_000, 10_000), Some(-30_000));
}

#[test]
fn handles_sequence_and_timestamp_wraparound() {
    let a = sample(1, 15_000);
    let b = Sample { handle: 0x0043, ..sample(u16::MAX, u32::MAX - 14_999) };
    assert_eq!(estimate(a, b, 10_000, 10_000), Some(10_000));
    assert_eq!(estimate(b, a, 10_000, 10_000), Some(-10_000));
}

#[test]
fn subtracts_event_phase_uncertainty() {
    let b = Sample { handle: 0x0043, ..sample(10, 1_000_000) };
    assert_eq!(estimate(sample(10, 1_019_999), b, 10_000, 30_000), Some(0));
    assert_eq!(estimate(sample(10, 1_020_000), b, 10_000, 30_000), Some(0));
    assert_eq!(estimate(sample(10, 1_030_000), b, 10_000, 30_000), Some(10_000));
    assert_eq!(estimate(b, sample(10, 1_030_000), 10_000, 30_000), Some(-10_000));

    assert_eq!(estimate(sample(10, 1_007_500), b, 7_500, 15_000), Some(0));
    assert_eq!(estimate(sample(10, 1_015_000), b, 7_500, 15_000), Some(7_500));
    assert_eq!(estimate(b, sample(10, 1_015_000), 7_500, 15_000), Some(-7_500));
}

#[test]
fn rejects_unsupported_or_invalid_timing() {
    let a = sample(10, 1_000_000);
    let b = Sample { handle: 0x0043, ..a };
    assert_eq!(estimate(Sample { offset: 1, ..a }, b, 10_000, 10_000), None);
    assert_eq!(estimate(a, Sample { offset: 1, ..b }, 10_000, 10_000), None);
    assert_eq!(estimate(a, b, 0, 10_000), None);
    assert_eq!(estimate(a, b, 10_000, 0), None);
    assert_eq!(estimate(a, b, 10_000, 15_000), None);
    assert_eq!(estimate(a, b, 10_000, 5_000), None);
    assert_eq!(estimate(Sample { stamp: 1_001_000_000, ..a }, b, 10_000, 10_000), None);
}

use super::super::IsoOut;
use std::cell::RefCell;

#[derive(Default)]
struct SyncOut {
    sent: RefCell<Vec<u16>>,
}

impl SyncOut {
    fn new() -> Self {
        Self::default()
    }
}

impl IsoOut for SyncOut {
    fn time_ms(&self) -> u32 {
        0
    }

    fn set_queue(&self, _packets: u8) {}

    fn send(&self, _cis: u16, _sequence_number: u16, _sdu: &[u8]) -> bool {
        true
    }

    fn timer_start(&self, _ms: u32) {}

    fn timer_stop(&self) {}

    fn supports_iso_tx_sync(&self) -> bool {
        true
    }

    fn read_iso_tx_sync(&self, cis: u16) {
        self.sent.borrow_mut().push(cis);
    }
}

fn sync_sample(handle: u16, seq: u16, stamp: u32) -> Sample {
    Sample { handle, seq, stamp, offset: 0 }
}

#[test]
fn reader_consumes_each_result_once() {
    let out = SyncOut::new();
    let mut reader = Reader::new([0x60, 0x61], 10_000);
    reader.begin(0, 100);
    reader.poll(&out, 199);
    assert!(out.sent.borrow().is_empty());

    reader.poll(&out, 201);
    reader.poll(&out, 202);
    assert_eq!(&*out.sent.borrow(), &[0x60]);

    reader.reply(0x60, Ok((110, 1_110_000, 0)), 203, 130, 10_000);
    reader.poll(&out, 205);
    assert_eq!(&*out.sent.borrow(), &[0x60, 0x61]);
    reader.reply(0x61, Ok((110, 1_100_000, 0)), 206, 130, 10_000);
    assert_eq!(reader.take(), Some(10_000));
    assert_eq!(reader.take(), None);
}

#[test]
fn reader_waits_for_the_next_window_when_too_little_time_is_left() {
    for start in [0u32, u32::MAX - 250] {
        let out = SyncOut::new();
        let mut reader = Reader::new([0x60, 0x61], 10_000);
        reader.begin(start, 100);
        reader.poll(&out, start.wrapping_add(490));
        assert!(out.sent.borrow().is_empty());

        assert_eq!(reader.take(), None);
        reader.begin(start.wrapping_add(500), 150);
        reader.poll(&out, start.wrapping_add(700));
        assert_eq!(&*out.sent.borrow(), &[0x60]);
    }
}

#[test]
fn reader_reports_negative_lag_and_discards_ambiguous_results() {
    for (event_us, first_stamp, second_stamp, expected) in
        [(10_000, 1_100_000, 1_110_000, Some(-10_000)), (30_000, 1_120_000, 1_100_000, None)]
    {
        let out = SyncOut::new();
        let mut reader = Reader::new([0x60, 0x61], event_us);
        reader.begin(0, 100);
        reader.poll(&out, 200);
        reader.reply(0x60, Ok((110, first_stamp, 0)), 201, 130, 10_000);
        reader.poll(&out, 202);
        reader.reply(0x61, Ok((110, second_stamp, 0)), 203, 130, 10_000);
        assert_eq!(reader.take(), expected);
        assert_eq!(reader.take(), None);
    }
}

#[test]
fn reader_discards_frozen_controller_timestamps_in_the_next_window() {
    let out = SyncOut::new();
    let mut reader = Reader::new([0x60, 0x61], 10_000);
    for (start, start_seq, seq, produced, expected) in [(0, 100, 119, 120, Some(0)), (500, 150, 169, 170, None)] {
        reader.begin(start, start_seq);
        reader.poll(&out, start + 200);
        reader.reply(0x60, Ok((seq, 1_190_000, 0)), start + 201, produced, 10_000);
        reader.poll(&out, start + 202);
        reader.reply(0x61, Ok((seq, 1_190_000, 0)), start + 203, produced, 10_000);
        assert_eq!(reader.take(), expected);
    }
    assert_eq!(&*out.sent.borrow(), &[0x60, 0x61, 0x60, 0x61]);
}

#[test]
fn reader_rejects_stale_and_wrong_handle_replies() {
    for invalid in
        [sync_sample(0x60, 99, 1_000_000), sync_sample(0x60, 130, 1_000_000), sync_sample(0x61, 110, 1_000_000)]
    {
        let out = SyncOut::new();
        let mut reader = Reader::new([0x60, 0x61], 10_000);
        reader.begin(0, 100);
        reader.poll(&out, 200);
        reader.reply(invalid.handle, Ok((invalid.seq, invalid.stamp, 0)), 201, 130, 10_000);
        reader.poll(&out, 202);
        assert_eq!(&*out.sent.borrow(), &[0x60]);
        assert_eq!(reader.take(), None);
    }
}

#[test]
fn reader_discards_failed_and_timed_out_commands() {
    for failed in [true, false] {
        let out = SyncOut::new();
        let mut reader = Reader::new([0x60, 0x61], 10_000);
        reader.begin(0, 100);
        reader.poll(&out, 200);
        if failed {
            reader.reply(0x60, Err(0x0c), 201, 130, 10_000);
        } else {
            reader.poll(&out, 351);
        }
        reader.poll(&out, 352);
        assert_eq!(&*out.sent.borrow(), &[0x60]);
        assert_eq!(reader.take(), None);
    }
}

#[test]
fn reader_reads_again_after_a_reply_later_than_the_timeout() {
    // The reply before the timer (false), or a poll that sees the timeout first
    for polled_first in [false, true] {
        let out = SyncOut::new();
        let mut reader = Reader::new([0x60, 0x61], 10_000);
        reader.begin(0, 100);
        reader.poll(&out, 200);
        if polled_first {
            reader.poll(&out, 420);
            assert!(reader.active(), "the reply is still parsed");
        }
        reader.reply(0x60, Ok((110, 1_100_000, 0)), 421, 140, 10_000);
        assert_eq!(reader.take(), None);
        assert!(!reader.active());

        reader.begin(500, 150);
        reader.poll(&out, 700);
        reader.reply(0x60, Ok((160, 1_610_000, 0)), 701, 180, 10_000);
        reader.poll(&out, 702);
        reader.reply(0x61, Ok((160, 1_600_000, 0)), 703, 180, 10_000);
        assert_eq!(reader.take(), Some(10_000));
        assert_eq!(&*out.sent.borrow(), &[0x60, 0x60, 0x61]);
    }
}

#[test]
fn reader_never_reports_a_controller_that_answers_zero() {
    // Sequence numbers and time stamps always zero, then the stamps alone
    for zero_seq in [true, false] {
        let out = SyncOut::new();
        let mut reader = Reader::new([0x60, 0x61], 10_000);
        for window in 0..4u32 {
            let (start, start_seq) = (window * 500, 100 + window as u16 * 50);
            let seq = if zero_seq { 0 } else { start_seq + 10 };
            reader.begin(start, start_seq);
            for handle in [0x60, 0x61] {
                reader.poll(&out, start + 200);
                reader.reply(handle, Ok((seq, 0, 0)), start + 201, start_seq + 20, 10_000);
            }
            assert_eq!(reader.take(), None);
        }
    }
}
