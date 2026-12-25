use std::{
    alloc::{alloc_zeroed, dealloc, handle_alloc_error, Layout},
    mem::{self, ManuallyDrop},
    ptr::{addr_of_mut, null_mut},
    slice,
    time::Instant,
};

use rustix::io::Errno;

use crate::{
    descriptors::TransferType,
    transfer::{
        internal::Pending, Allocator, Buffer, Completion, ControlIn, ControlOut, Direction,
        TransferError, SETUP_PACKET_SIZE,
    },
};

use super::{
    errno_to_transfer_error,
    usbfs::{
        IsoPacketDesc, Urb, USBDEVFS_URB_ISO_ASAP, USBDEVFS_URB_TYPE_BULK,
        USBDEVFS_URB_TYPE_CONTROL, USBDEVFS_URB_TYPE_INTERRUPT, USBDEVFS_URB_TYPE_ISO,
    },
};

/// Linux-specific transfer state.
///
/// This logically contains a `Vec` with urb.buffer and capacity.
/// It also owns the `urb` allocation itself, which is stored out-of-line
/// to enable isochronous transfers to allocate the variable-length
/// `iso_packet_desc` array.
pub struct TransferData {
    urb: *mut Urb,
    /// BlueCaster patch: how many `IsoPacketDesc` were allocated after the
    /// URB
    iso_capacity: usize,
    capacity: u32,
    allocator: Allocator,
    pub(crate) deadline: Option<Instant>,
}

unsafe impl Send for TransferData {}
unsafe impl Sync for TransferData {}

impl TransferData {
    pub(super) fn new(endpoint: u8, ep_type: TransferType) -> TransferData {
        Self::with_iso_packets(endpoint, ep_type, 0)
    }

    /// The URB with room for `packets` packet descriptors after it, and
    /// where they start
    fn urb_layout(packets: usize) -> (Layout, usize) {
        let descs = Layout::array::<IsoPacketDesc>(packets).expect("too many packets");
        Layout::new::<Urb>().extend(descs).expect("too many packets")
    }

    pub(super) fn with_iso_packets(
        endpoint: u8,
        ep_type: TransferType,
        iso_capacity: usize,
    ) -> TransferData {
        let ep_type = match ep_type {
            TransferType::Control => USBDEVFS_URB_TYPE_CONTROL,
            TransferType::Interrupt => USBDEVFS_URB_TYPE_INTERRUPT,
            TransferType::Bulk => USBDEVFS_URB_TYPE_BULK,
            TransferType::Isochronous => USBDEVFS_URB_TYPE_ISO,
        };

        let mut empty = ManuallyDrop::new(Vec::new());

        let (layout, _) = Self::urb_layout(iso_capacity);
        // SAFETY: the layout is not empty, as `Urb` is not. Zeros are valid
        // descriptors, and the `Urb` is written before it is used.
        let urb = unsafe {
            let urb = alloc_zeroed(layout).cast::<Urb>();
            if urb.is_null() {
                handle_alloc_error(layout);
            }
            urb.write(Urb {
                ep_type,
                endpoint,
                status: 0,
                flags: 0,
                buffer: empty.as_mut_ptr(),
                buffer_length: 0,
                actual_length: 0,
                start_frame: 0,
                number_of_packets_or_stream_id: 0,
                error_count: 0,
                signr: 0,
                usercontext: null_mut(),
            });
            urb
        };

        TransferData {
            urb,
            iso_capacity,
            capacity: 0,
            allocator: Allocator::Default,
            deadline: None,
        }
    }

    pub(super) fn new_control_out(data: ControlOut) -> TransferData {
        let mut t = TransferData::new(0x00, TransferType::Control);
        let mut buffer = Buffer::new(SETUP_PACKET_SIZE.checked_add(data.data.len()).unwrap());
        buffer.extend_from_slice(&data.setup_packet());
        buffer.extend_from_slice(data.data);
        t.set_buffer(buffer);
        t
    }

    pub(super) fn new_control_in(data: ControlIn) -> TransferData {
        let mut t = TransferData::new(0x80, TransferType::Control);
        let mut buffer = Buffer::new(SETUP_PACKET_SIZE.checked_add(data.length as usize).unwrap());
        buffer.extend_from_slice(&data.setup_packet());
        t.set_buffer(buffer);
        t
    }

    pub fn set_buffer(&mut self, buf: Buffer) {
        debug_assert!(self.capacity == 0);
        let buf = ManuallyDrop::new(buf);
        self.capacity = buf.capacity;
        self.urb_mut().buffer = buf.ptr;
        self.urb_mut().actual_length = 0;
        self.urb_mut().buffer_length = match Direction::from_address(self.urb().endpoint) {
            Direction::Out => buf.len as i32,
            Direction::In => buf.requested_len as i32,
        };
        self.allocator = buf.allocator;
    }

    pub fn take_completion(&mut self) -> Completion {
        let status = self.status();
        let requested_len = self.urb().buffer_length as u32;
        let actual_len = self.urb().actual_length as usize;
        let len = match Direction::from_address(self.urb().endpoint) {
            Direction::Out => self.urb().buffer_length as u32,
            Direction::In => self.urb().actual_length as u32,
        };

        let mut empty = ManuallyDrop::new(Vec::new());
        let ptr = mem::replace(&mut self.urb_mut().buffer, empty.as_mut_ptr());
        let capacity = mem::replace(&mut self.capacity, 0);
        self.urb_mut().buffer_length = 0;
        self.urb_mut().actual_length = 0;
        let allocator = mem::replace(&mut self.allocator, Allocator::Default);

        Completion {
            status,
            actual_len,
            buffer: Buffer {
                ptr,
                len,
                requested_len,
                capacity,
                allocator,
            },
        }
    }

    pub(super) fn iso_capacity(&self) -> usize {
        self.iso_capacity
    }

    /// The packet descriptors in use
    pub(super) fn iso_packets(&self) -> &[IsoPacketDesc] {
        let n = (self.urb().number_of_packets_or_stream_id as usize).min(self.iso_capacity);
        // SAFETY: the descriptors were allocated with the URB, zeroed, and
        // nothing else accesses them while the transfer is idle
        unsafe {
            let first = self.urb.cast::<u8>().add(Self::urb_layout(self.iso_capacity).1);
            slice::from_raw_parts(first.cast(), n)
        }
    }

    /// Sets up an isochronous transfer: `buffer` holds the packets one after
    /// the other, `lengths` the room of each. As soon as possible, which is
    /// right after the endpoint's transfers in flight.
    pub(super) fn set_iso(&mut self, buffer: Vec<u8>, lengths: &[usize]) {
        assert!(lengths.len() <= self.iso_capacity);
        let total = lengths.iter().try_fold(0usize, |sum, n| sum.checked_add(*n));
        assert_eq!(total, Some(buffer.len()));
        self.set_buffer(Buffer::from(buffer));
        let urb = self.urb_mut();
        urb.flags = USBDEVFS_URB_ISO_ASAP;
        urb.status = 0;
        urb.error_count = 0;
        urb.number_of_packets_or_stream_id = lengths.len() as u32;
        let (first, urb) = (Self::urb_layout(self.iso_capacity).1, self.urb.cast::<u8>());
        for (i, length) in lengths.iter().enumerate() {
            let desc = IsoPacketDesc {
                length: *length as u32,
                ..Default::default()
            };
            // SAFETY: i is below the capacity allocated after the URB
            unsafe { urb.add(first).cast::<IsoPacketDesc>().add(i).write(desc) };
        }
    }

    /// The buffer of [`Self::set_iso`] back, in its full length: packets may
    /// be short anywhere in it
    pub(super) fn take_iso_buffer(&mut self) -> Vec<u8> {
        let len = self.urb().buffer_length as u32;
        let mut buffer = self.take_completion().buffer;
        // SAFETY: `set_iso` was given this many initialized bytes
        buffer.len = len;
        buffer.into_vec()
    }

    #[inline]
    pub(super) fn urb(&self) -> &Urb {
        unsafe { &*self.urb }
    }

    #[inline]
    pub(super) fn urb_mut(&mut self) -> &mut Urb {
        unsafe { &mut *self.urb }
    }

    #[inline]
    pub(super) fn urb_ptr(&self) -> *mut Urb {
        self.urb
    }

    #[inline]
    pub fn status(&self) -> Result<(), TransferError> {
        if self.urb().status == 0 {
            return Ok(());
        }

        // It's sometimes positive, sometimes negative, but rustix panics if negative.
        Err(errno_to_transfer_error(Errno::from_raw_os_error(
            self.urb().status.abs(),
        )))
    }

    #[inline]
    pub fn control_in_data(&self) -> &[u8] {
        debug_assert!(self.urb().endpoint == 0x80);
        let urb = self.urb();
        unsafe {
            slice::from_raw_parts(
                urb.buffer.add(SETUP_PACKET_SIZE),
                urb.actual_length as usize,
            )
        }
    }
}

impl Pending<TransferData> {
    pub fn urb_ptr(&self) -> *mut Urb {
        // Get urb pointer without dereferencing as `TransferData`, because
        // it may be mutably aliased.
        unsafe { *addr_of_mut!((*self.as_ptr()).urb) }
    }
}

impl Drop for TransferData {
    fn drop(&mut self) {
        unsafe {
            drop(self.take_completion());
            dealloc(self.urb.cast(), Self::urb_layout(self.iso_capacity).0);
        }
    }
}
