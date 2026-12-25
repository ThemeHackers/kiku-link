//! BlueCaster patch (see SOURCE.txt): isochronous transfers on the queue,
//! the reaping and the notification the other transfers use.

use std::{
    collections::VecDeque,
    sync::Arc,
    task::{Context, Poll},
    time::Duration,
};

use log::debug;
use rustix::io::Errno;

use super::{usbfs, EndpointInner, LinuxInterface, TransferData};
use crate::{
    descriptors::{EndpointDescriptor, TransferType},
    isoch::{IsochCompletion, IsochPacket},
    transfer::internal::{notify_completion, take_completed_from_queue, Idle, Pending},
    Error, Speed,
};

pub(crate) struct LinuxIsochEndpoint {
    inner: Arc<EndpointInner>,
    /// In the order they were submitted, which is the order they complete in
    pending: VecDeque<Pending<TransferData>>,
    idle: Vec<Idle<TransferData>>,
}

impl LinuxInterface {
    /// The caller checked that the descriptor is an isochronous endpoint's
    pub(crate) fn isoch_endpoint(
        self: &Arc<Self>,
        descriptor: EndpointDescriptor,
    ) -> Result<LinuxIsochEndpoint, Error> {
        let endpoint = self.endpoint(descriptor)?;
        Ok(LinuxIsochEndpoint {
            inner: endpoint.inner.clone(),
            pending: VecDeque::new(),
            idle: Vec::new(),
        })
    }
}

impl LinuxIsochEndpoint {
    pub(crate) fn speed(&self) -> Option<Speed> {
        self.inner.interface.device.speed()
    }

    pub(crate) fn pending(&self) -> usize {
        self.pending.len()
    }

    /// `Err`: the errno the submission failed with
    pub(crate) fn submit(&mut self, buffer: Vec<u8>, lengths: &[usize]) -> Result<(), u32> {
        let fits = |t: &Idle<TransferData>| t.iso_capacity() >= lengths.len();
        let mut transfer = match self.idle.iter().position(fits) {
            Some(i) => self.idle.swap_remove(i),
            None => Idle::new(
                self.inner.clone(),
                TransferData::with_iso_packets(
                    self.inner.address,
                    TransferType::Isochronous,
                    lengths.len(),
                ),
            ),
        };
        transfer.set_iso(buffer, lengths);
        let pending = transfer.pre_submit();
        let urb = pending.urb_ptr();
        // SAFETY: the URB comes from an idle transfer, with as many packet
        // descriptors as it says and a buffer that holds them all
        let submitted = unsafe {
            (*urb).usercontext = pending.as_ptr().cast();
            usbfs::submit_urb(&self.inner.interface.device.fd, urb)
        };
        match submitted {
            Ok(()) => {
                self.pending.push_back(pending);
                Ok(())
            }
            Err(e) => {
                debug!(
                    "Failed to submit isochronous URB on ep {:x}: {e}",
                    self.inner.address
                );
                // SAFETY: the kernel did not take the transfer: it is
                // complete, and still ours
                let mut transfer = unsafe {
                    notify_completion::<TransferData>(pending.as_ptr());
                    pending.into_idle()
                };
                transfer.take_iso_buffer();
                self.idle.push(transfer);
                Err(e.raw_os_error() as u32)
            }
        }
    }

    pub(crate) fn poll_next_complete(&mut self, cx: &mut Context) -> Poll<IsochCompletion> {
        self.inner.notify.subscribe(cx);
        match self.take_completed() {
            Some(c) => Poll::Ready(c),
            None => Poll::Pending,
        }
    }

    pub(crate) fn wait_next_complete(&mut self, timeout: Duration) -> Option<IsochCompletion> {
        let inner = self.inner.clone();
        inner
            .notify
            .wait_timeout(timeout, || self.take_completed())
    }

    fn take_completed(&mut self) -> Option<IsochCompletion> {
        if self.pending.is_empty() {
            return None;
        }
        let mut transfer = take_completed_from_queue(&mut self.pending)?;
        let status = match transfer.urb().status {
            0 => Ok(()),
            // Sometimes positive, sometimes negative
            e => Err(e.unsigned_abs()),
        };
        let packets = transfer
            .iso_packets()
            .iter()
            .map(|p| IsochPacket {
                length: p.length as usize,
                actual_length: p.actual_length.min(p.length) as usize,
                status: p.status as i32,
            })
            .collect();
        let buffer = transfer.take_iso_buffer();
        self.idle.push(transfer);
        Some(IsochCompletion {
            status,
            packets,
            buffer,
        })
    }

    pub(crate) fn cancel_all(&mut self) {
        // The last first, so that none takes the place of one before it
        for transfer in self.pending.iter_mut().rev() {
            self.inner.interface.device.cancel(transfer);
        }
    }
}

impl Drop for LinuxIsochEndpoint {
    fn drop(&mut self) {
        self.cancel_all();
    }
}

/// The errno values [`IsochCompletion`] and the submission give for a device
/// that is gone
pub(crate) fn is_disconnected(errno: u32) -> bool {
    [Errno::NODEV, Errno::SHUTDOWN]
        .iter()
        .any(|e| e.raw_os_error() as u32 == errno)
}
