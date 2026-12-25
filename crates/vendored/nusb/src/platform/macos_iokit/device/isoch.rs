//! BlueCaster patch (see SOURCE.txt): isochronous transfers, on the event
//! loop and the completion queue the other transfers use.
//!
//! IOKit starts a transfer on the bus frame (1 ms) it is told, and has no "as
//! soon as possible": [`Schedule`] picks the frame. The packets of a transfer
//! are described by a list of `IOUSBIsocFrame`, one for each transfer
//! opportunity: a frame at full speed, a microframe at high speed (Apple, USB
//! Device Interface Guide). What that means for a high speed endpoint that is
//! not served in every microframe is not documented, so those are refused.

use std::{
    collections::VecDeque,
    ffi::c_void,
    sync::Arc,
    task::{Context, Poll},
    time::Duration,
};

use io_kit_sys::ret::{
    kIOReturnAborted, kIOReturnBadArgument, kIOReturnInvalid, kIOReturnIsoTooOld,
    kIOReturnNoDevice, kIOReturnNotAttached, kIOReturnOffline, kIOReturnSuccess,
    kIOReturnUnderrun, IOReturn,
};
use log::debug;

use super::{EndpointInner, MacInterface};
use crate::{
    descriptors::EndpointDescriptor,
    isoch::{IsochCompletion, IsochPacket},
    platform::macos_iokit::{iokit::call_iokit_function, iokit_c::IOUSBIsocFrame},
    transfer::{
        internal::{notify_completion, take_completed_from_queue, Idle, Notify, Pending},
        Direction,
    },
    Error, ErrorKind, Speed,
};

/// How many frames ahead of the current one a stream starts. Apple documents
/// no minimum; a start that IOKit finds too late doubles it.
const FIRST_LEAD: u64 = 4;
const MAX_LEAD: u64 = 32;

/// Chooses the frame each transfer starts on
struct Schedule {
    /// The frame after the last transfer submitted
    next: Option<u64>,
    lead: u64,
}

impl Schedule {
    fn new() -> Schedule {
        Schedule {
            next: None,
            lead: FIRST_LEAD,
        }
    }

    /// Right after the last transfer; as soon as possible if that frame is
    /// (almost) over
    fn start(&self, now: u64) -> u64 {
        match self.next {
            Some(next) if next > now + 1 => next,
            _ => now + self.lead,
        }
    }

    fn submitted(&mut self, start: u64, frames: u64) {
        self.next = Some(start + frames);
    }

    /// IOKit found a start too late. False: there is no more room for a
    /// longer lead.
    fn too_late(&mut self) -> bool {
        let longer = (self.lead * 2).min(MAX_LEAD);
        let more = longer > self.lead;
        self.lead = longer;
        more
    }
}

/// Packets in a bus frame of 1 ms, None if the endpoint is not supported:
/// `frame_time` is what GetFrameListTime gives, `interval` the descriptor's
/// bInterval
fn packets_per_frame(frame_time: u32, interval: u8) -> Option<usize> {
    match (frame_time, interval) {
        // kUSBFullSpeedMicrosecondsInFrame
        (1000, 0 | 1) => Some(1),
        // kUSBHighSpeedMicrosecondsInFrame
        (125, 0 | 1) => Some(8),
        _ => None,
    }
}

/// The list for packets of `lengths`; None if one is too long for it
fn frame_list(lengths: &[usize]) -> Option<Vec<IOUSBIsocFrame>> {
    lengths
        .iter()
        .map(|&length| {
            Some(IOUSBIsocFrame {
                // One IOKit does not get to counts as failed
                frStatus: kIOReturnInvalid,
                frReqCount: u16::try_from(length).ok()?,
                frActCount: 0,
            })
        })
        .collect()
}

/// An underrun is a packet shorter than its room
#[allow(non_upper_case_globals)]
fn is_ok(status: IOReturn) -> bool {
    matches!(status, kIOReturnSuccess | kIOReturnUnderrun)
}

/// The result of a transfer as a whole. IOKit's can be the error of a single
/// packet, so one good packet is enough, unless the transfer was cut off.
#[allow(non_upper_case_globals)]
fn transfer_result(status: IOReturn, frames: &[IOUSBIsocFrame]) -> Result<(), u32> {
    let cut_off = matches!(status, kIOReturnAborted) || is_disconnected(status as u32);
    if is_ok(status) || (!cut_off && frames.iter().any(|f| is_ok(f.frStatus))) {
        Ok(())
    } else {
        Err(status as u32)
    }
}

fn packet(frame: &IOUSBIsocFrame) -> IsochPacket {
    IsochPacket {
        length: frame.frReqCount.into(),
        actual_length: frame.frActCount.min(frame.frReqCount).into(),
        status: if is_ok(frame.frStatus) {
            0
        } else {
            frame.frStatus
        },
    }
}

/// The calls to IOKit, apart so that tests can do without a device
trait IsochPipe: Send + Sync + 'static {
    /// The bus frame now
    fn bus_frame(&self) -> Result<u64, IOReturn>;

    /// Starts a transfer. On success [`isoch_callback`] is called with
    /// `refcon` once.
    ///
    /// ### Safety
    /// `frames` points to `count` frames and `buffer` to the bytes they add
    /// up to. Both stay valid and untouched until the callback.
    unsafe fn submit(
        &self,
        start: u64,
        buffer: *mut u8,
        frames: *mut IOUSBIsocFrame,
        count: u32,
        refcon: *mut c_void,
    ) -> IOReturn;

    fn abort(&self) -> IOReturn;
}

/// A pipe of a claimed interface
pub(crate) struct IoKitPipe(Arc<EndpointInner>);

impl IsochPipe for IoKitPipe {
    fn bus_frame(&self) -> Result<u64, IOReturn> {
        self.0.interface.interface.bus_frame()
    }

    unsafe fn submit(
        &self,
        start: u64,
        buffer: *mut u8,
        frames: *mut IOUSBIsocFrame,
        count: u32,
        refcon: *mut c_void,
    ) -> IOReturn {
        let (raw, pipe) = (self.0.interface.interface.raw, self.0.pipe_ref);
        let buffer = buffer.cast::<c_void>();
        // SAFETY: the interface is open, and the caller vouches for the rest
        unsafe {
            match Direction::from_address(self.0.address) {
                Direction::In => call_iokit_function!(
                    raw,
                    ReadIsochPipeAsync(
                        pipe,
                        buffer,
                        start,
                        count,
                        frames,
                        Some(isoch_callback),
                        refcon
                    )
                ),
                Direction::Out => call_iokit_function!(
                    raw,
                    WriteIsochPipeAsync(
                        pipe,
                        buffer,
                        start,
                        count,
                        frames,
                        Some(isoch_callback),
                        refcon
                    )
                ),
            }
        }
    }

    fn abort(&self) -> IOReturn {
        // SAFETY: the interface is open as long as the endpoint exists
        unsafe { call_iokit_function!(self.0.interface.interface.raw, AbortPipe(self.0.pipe_ref)) }
    }
}

/// What has to stay in place while a transfer is in flight
struct IsochTransfer {
    buffer: Vec<u8>,
    frames: Vec<IOUSBIsocFrame>,
    status: IOReturn,
}

struct Inner<P> {
    pipe: P,
    notify: Notify,
}

impl<P> AsRef<Notify> for Inner<P> {
    fn as_ref(&self) -> &Notify {
        &self.notify
    }
}

/// The endpoint, on any [`IsochPipe`]
struct Stream<P: IsochPipe> {
    inner: Arc<Inner<P>>,
    /// In the order they were submitted, which is the order they complete in
    pending: VecDeque<Pending<IsochTransfer>>,
    schedule: Schedule,
    /// Packets in a bus frame
    per_frame: usize,
}

impl<P: IsochPipe> Stream<P> {
    fn new(pipe: P, per_frame: usize) -> Stream<P> {
        Stream {
            inner: Arc::new(Inner {
                pipe,
                notify: Notify::new(),
            }),
            pending: VecDeque::new(),
            schedule: Schedule::new(),
            per_frame,
        }
    }

    fn submit(&mut self, buffer: Vec<u8>, lengths: &[usize]) -> Result<(), u32> {
        let total = lengths
            .iter()
            .try_fold(0usize, |sum, n| sum.checked_add(*n));
        assert_eq!(total, Some(buffer.len()));
        let bad = kIOReturnBadArgument as u32;
        // Every transfer starts on a frame, so it has to fill its last one
        if lengths.is_empty() || lengths.len() % self.per_frame != 0 {
            return Err(bad);
        }
        let count = u32::try_from(lengths.len()).map_err(|_| bad)?;
        let bus_frames = (lengths.len() / self.per_frame) as u64;

        let mut transfer = Idle::new(
            self.inner.clone(),
            IsochTransfer {
                buffer,
                frames: frame_list(lengths).ok_or(bad)?,
                status: kIOReturnSuccess,
            },
        );
        let (data, frames) = (transfer.buffer.as_mut_ptr(), transfer.frames.as_mut_ptr());
        let pending = transfer.pre_submit();
        let refcon = pending.as_ptr().cast::<c_void>();

        let status = loop {
            let start = match self.inner.pipe.bus_frame() {
                Ok(now) => self.schedule.start(now),
                Err(e) => break e,
            };
            // SAFETY: both pointers are into the pending transfer, which is
            // not touched or freed before its callback; a call that fails
            // does not keep them
            let status = unsafe {
                self.inner
                    .pipe
                    .submit(start, data, frames, count, refcon)
            };
            if status == kIOReturnSuccess {
                self.schedule.submitted(start, bus_frames);
                self.pending.push_back(pending);
                return Ok(());
            }
            if status != kIOReturnIsoTooOld || !self.schedule.too_late() {
                break status;
            }
            // Its frame is over: not to be tried again
            self.schedule.next = None;
        };

        debug!("Failed to submit isochronous transfer: {status:x}");
        // SAFETY: IOKit did not take the transfer: it is complete, and ours
        unsafe {
            notify_completion::<IsochTransfer>(pending.as_ptr());
            drop(pending.into_idle());
        }
        Err(status as u32)
    }

    fn poll_next_complete(&mut self, cx: &mut Context) -> Poll<IsochCompletion> {
        self.inner.notify.subscribe(cx);
        match self.take_completed() {
            Some(c) => Poll::Ready(c),
            None => Poll::Pending,
        }
    }

    fn wait_next_complete(&mut self, timeout: Duration) -> Option<IsochCompletion> {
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
        if transfer.status == kIOReturnIsoTooOld {
            self.schedule.too_late();
        }
        Some(IsochCompletion {
            status: transfer_result(transfer.status, &transfer.frames),
            packets: transfer.frames.iter().map(packet).collect(),
            buffer: std::mem::take(&mut transfer.buffer),
        })
    }

    fn cancel_all(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let status = self.inner.pipe.abort();
        debug!("Cancelled isochronous transfers. status={status:x}");
        self.schedule.next = None;
    }
}

impl<P: IsochPipe> Drop for Stream<P> {
    fn drop(&mut self) {
        // Those in flight free themselves in their callbacks
        self.cancel_all();
    }
}

/// The third argument is the frame list, which the transfer has anyway
unsafe extern "C" fn isoch_callback(refcon: *mut c_void, result: IOReturn, _: *mut c_void) {
    let transfer: *mut IsochTransfer = refcon.cast();
    // SAFETY: `refcon` is the pending transfer of `Stream::submit`, and IOKit
    // is done with it
    unsafe {
        (*transfer).status = result;
        notify_completion::<IsochTransfer>(transfer)
    }
}

pub(crate) struct MacIsochEndpoint {
    stream: Stream<IoKitPipe>,
    speed: Option<Speed>,
}

impl MacInterface {
    /// The caller checked that the descriptor is an isochronous endpoint's
    pub(crate) fn isoch_endpoint(
        self: &Arc<Self>,
        descriptor: EndpointDescriptor,
    ) -> Result<MacIsochEndpoint, Error> {
        let interval = descriptor.interval();
        let inner = self.endpoint(descriptor)?.inner.clone();
        let os_error = |message| move |e| Error::new_os(ErrorKind::Other, message, e);

        // Selecting an alternate setting works without the bandwidth for it:
        // its pipes then have no room (Apple, USB Device Interface Guide)
        let room = self
            .interface
            .pipe_max_packet_size(inner.pipe_ref)
            .map_err(os_error("failed to get the properties of the pipe"))?;
        if room == 0 {
            return Err(Error::new(
                ErrorKind::Other,
                "not enough USB bandwidth for the isochronous endpoint",
            ));
        }

        let frame_time = self
            .interface
            .frame_list_time()
            .map_err(os_error("failed to get the frame time of the bus"))?;
        let Some(per_frame) = packets_per_frame(frame_time, interval) else {
            return Err(Error::new(
                ErrorKind::Unsupported,
                "isochronous endpoint with an unsupported interval",
            ));
        };

        Ok(MacIsochEndpoint {
            stream: Stream::new(IoKitPipe(inner), per_frame),
            speed: self.device.speed(),
        })
    }
}

impl MacIsochEndpoint {
    pub(crate) fn speed(&self) -> Option<Speed> {
        self.speed
    }

    pub(crate) fn pending(&self) -> usize {
        self.stream.pending.len()
    }

    /// `Err`: the IOReturn the submission failed with
    pub(crate) fn submit(&mut self, buffer: Vec<u8>, lengths: &[usize]) -> Result<(), u32> {
        self.stream.submit(buffer, lengths)
    }

    pub(crate) fn poll_next_complete(&mut self, cx: &mut Context) -> Poll<IsochCompletion> {
        self.stream.poll_next_complete(cx)
    }

    pub(crate) fn wait_next_complete(&mut self, timeout: Duration) -> Option<IsochCompletion> {
        self.stream.wait_next_complete(timeout)
    }

    pub(crate) fn cancel_all(&mut self) {
        self.stream.cancel_all()
    }
}

/// The IOReturn values [`IsochCompletion`] and the submission give for a
/// device that is gone
#[allow(non_upper_case_globals)]
pub(crate) fn is_disconnected(code: u32) -> bool {
    matches!(
        code as IOReturn,
        kIOReturnNoDevice | kIOReturnNotAttached | kIOReturnOffline
    )
}

#[cfg(test)]
mod tests;
