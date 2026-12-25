//! Bookkeeping of transfers in flight: which slots of a stream are taken,
//! and how many transfers an interface or stream still has to get back.
//! Atomics, so completion routines need no lock.

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Whether a stream's slot has a transfer pending. Valid when zeroed: free.
#[derive(Debug, Default)]
pub struct Busy(AtomicBool);

impl Busy {
    /// Reserves the slot; false: a transfer is pending in it
    #[must_use]
    pub fn take(&self) -> bool {
        self.0.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_ok()
    }

    /// The slot's transfer completed or was never sent
    pub fn release(&self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Transfers sent and not completed. Valid when zeroed: none.
#[derive(Debug, Default)]
pub struct InFlight(AtomicU32);

impl InFlight {
    /// Before a transfer is sent
    pub fn add(&self) {
        self.0.fetch_add(1, Ordering::AcqRel);
    }

    /// Once for each [`InFlight::add`]: the transfer completed or was not
    /// sent
    pub fn done(&self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }

    pub fn is_empty(&self) -> bool {
        self.0.load(Ordering::Acquire) == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slot_takes_one_transfer_at_a_time() {
        let slot = Busy::default();
        assert!(slot.take());
        assert!(!slot.take());
        assert!(!slot.take(), "a refused take leaves it busy");
        slot.release();
        assert!(slot.take());
    }

    #[test]
    fn one_of_many_racing_takes_wins() {
        let slot = Busy::default();
        let won = AtomicU32::new(0);
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    if slot.take() {
                        won.fetch_add(1, Ordering::Relaxed);
                    }
                });
            }
        });
        assert_eq!(won.into_inner(), 1);
    }

    #[test]
    fn the_count_is_empty_after_every_transfer_is_back() {
        let n = InFlight::default();
        assert!(n.is_empty());
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    for _ in 0..1000 {
                        n.add();
                        assert!(!n.is_empty());
                        n.done();
                    }
                });
            }
        });
        assert!(n.is_empty());
    }
}
