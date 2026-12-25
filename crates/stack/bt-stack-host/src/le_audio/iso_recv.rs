//! Receiving ISO SDUs: the source ASEs of a conversational stream (the
//! headset microphone). The stack tells each SDU with its sequence number
//! and status; [`IsoRx`] moves them into a lock-free ring
//! ([`RxSdu`], fixed size, no allocation per packet); the consumer end
//! ([`LeRxHandle`]) goes to the decode thread (pipeline's `le_rx`). A lost
//! SDU often produces no packet at all: the decoder conceals by sequence
//! numbers.

use std::sync::Arc;
use std::sync::atomic::Ordering;

pub use media_queue::iso::{ISO_STATUS_VALID, LeRxHandle, LeRxStats, LeRxStream, MAX_RX_SDU, RxSdu};

/// SDUs the ring holds (64 x 10 ms: far more than the decode thread ever
/// lags behind)
pub const RX_RING_SDUS: usize = 64;

/// Fills the ring
pub(crate) struct IsoRx {
    producer: rtrb::Producer<RxSdu>,
    /// CIS handle per stream index
    handles: Vec<u16>,
    stats: Arc<LeRxStats>,
    logged_full: bool,
}

impl IsoRx {
    pub(crate) fn new(producer: rtrb::Producer<RxSdu>, handles: &[u16], stats: Arc<LeRxStats>) -> IsoRx {
        tracing::info!("LE Audio: receiving the microphone on CIS {handles:04X?}");
        IsoRx { producer, handles: handles.to_vec(), stats, logged_full: false }
    }

    /// True when it belonged to a source stream
    pub(crate) fn on_sdu(&mut self, handle: u16, sequence: u16, status: u8, data: &[u8]) -> bool {
        let index = self.handles.iter().position(|&h| h == handle).filter(|_| data.len() <= MAX_RX_SDU);
        let Some(index) = index else {
            self.stats.ignored.fetch_add(1, Ordering::Relaxed);
            return false;
        };
        self.stats.packets.fetch_add(1, Ordering::Relaxed);
        if status != ISO_STATUS_VALID {
            self.stats.bad_status.fetch_add(1, Ordering::Relaxed);
        }
        let mut sdu = RxSdu { stream: index as u8, sequence, status, len: data.len() as u16, data: [0; MAX_RX_SDU] };
        sdu.data[..data.len()].copy_from_slice(data);
        if self.producer.push(sdu).is_err() {
            self.stats.ring_full.fetch_add(1, Ordering::Relaxed);
            if !std::mem::replace(&mut self.logged_full, true) {
                tracing::warn!("LE Audio: microphone SDUs dropped: the decoder does not keep up");
            }
        }
        true
    }
}

impl Drop for IsoRx {
    fn drop(&mut self) {
        tracing::info!(
            "LE Audio: stopped receiving: {} SDU(s), {} with a bad status, {} dropped, {} ignored",
            self.stats.packets.load(Ordering::Relaxed),
            self.stats.bad_status.load(Ordering::Relaxed),
            self.stats.ring_full.load(Ordering::Relaxed),
            self.stats.ignored.load(Ordering::Relaxed)
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_the_ring_by_stream() {
        let (producer, mut consumer) = rtrb::RingBuffer::new(2);
        let stats = Arc::new(LeRxStats::default());
        let mut rx = IsoRx::new(producer, &[0x60, 0x62], stats.clone());
        assert!(rx.on_sdu(0x62, 5, 0, &[1, 2]));
        assert!(!rx.on_sdu(0x61, 5, 0, &[1, 2]), "not a source CIS");
        assert!(!rx.on_sdu(0x60, 5, 0, &[0; MAX_RX_SDU + 1]));
        assert!(rx.on_sdu(0x60, 9, 1, &[3]));
        assert!(rx.on_sdu(0x60, 10, 0, &[4]));
        let a = consumer.pop().unwrap();
        assert_eq!((a.stream, a.sequence, a.status, a.sdu()), (1, 5, 0, &[1u8, 2][..]));
        let b = consumer.pop().unwrap();
        assert_eq!((b.stream, b.sequence, b.status, b.sdu()), (0, 9, 1, &[3u8][..]));
        assert!(consumer.pop().is_err());
        assert_eq!(stats.packets.load(Ordering::Relaxed), 3);
        assert_eq!(stats.bad_status.load(Ordering::Relaxed), 1);
        assert_eq!(stats.ring_full.load(Ordering::Relaxed), 1);
        assert_eq!(stats.ignored.load(Ordering::Relaxed), 2);
        drop(rx);
        assert!(consumer.is_abandoned());
    }
}
