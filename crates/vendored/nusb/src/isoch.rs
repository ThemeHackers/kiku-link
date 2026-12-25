//! BlueCaster patch (see SOURCE.txt): isochronous transfers, on Linux and
//! macOS only. Error codes are the system's: errno on Linux, IOReturn on
//! macOS.
//!
//! Open an endpoint of the current alternate setting with
//! [`Interface::isoch_endpoint`](crate::Interface::isoch_endpoint). Its
//! transfers complete in the order they were submitted. One submitted while
//! others are in flight follows them without a gap; without any in flight it
//! starts as soon as possible.

use std::{
    task::{Context, Poll},
    time::Duration,
};

use crate::{platform, Speed};

/// One packet of a completed transfer
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IsochPacket {
    /// Its room in the buffer, as submitted
    pub length: usize,
    /// How much of it was transferred
    pub actual_length: usize,
    /// 0, or the error (Linux: a negative errno)
    pub status: i32,
}

/// A completed transfer
#[derive(Debug)]
pub struct IsochCompletion {
    /// Whether the transfer as a whole ran. Single packets can still
    /// have failed.
    pub status: Result<(), u32>,
    /// The packets, in order
    pub packets: Vec<IsochPacket>,
    /// The buffer submitted. Every packet starts where the `length`s before
    /// it end, however much was transferred.
    pub buffer: Vec<u8>,
}

/// Exclusive access to an isochronous endpoint. Dropping it cancels what is
/// in flight.
pub struct IsochEndpoint {
    pub(crate) backend: platform::IsochEndpoint,
}

impl IsochEndpoint {
    /// The speed the device runs at
    pub fn speed(&self) -> Option<Speed> {
        self.backend.speed()
    }

    /// Transfers submitted and not yet returned as completed
    pub fn pending(&self) -> usize {
        self.backend.pending()
    }

    /// Submits a transfer of one packet for each of `lengths`, which add up
    /// to the length of `buffer`. `Err`: it was not submitted.
    ///
    /// ### Panics
    /// * If the lengths do not add up to the buffer's.
    pub fn submit(&mut self, buffer: Vec<u8>, lengths: &[usize]) -> Result<(), u32> {
        self.backend.submit(buffer, lengths)
    }

    /// The next completed transfer. Pending also with none in flight.
    pub fn poll_next_complete(&mut self, cx: &mut Context<'_>) -> Poll<IsochCompletion> {
        self.backend.poll_next_complete(cx)
    }

    /// The next completed transfer; None after `timeout`
    pub fn wait_next_complete(&mut self, timeout: Duration) -> Option<IsochCompletion> {
        self.backend.wait_next_complete(timeout)
    }

    /// Cancels every transfer in flight. Each still completes.
    pub fn cancel_all(&mut self) {
        self.backend.cancel_all()
    }
}

/// Whether an error code from here says that the device is gone
pub fn is_disconnected(code: u32) -> bool {
    platform::isoch_is_disconnected(code)
}
