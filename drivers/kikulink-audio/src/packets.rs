//! What playing and recording streams have in common: the packets Windows
//! shares with the driver, the performance counter, the lock and the timer.

use core::mem::{size_of, zeroed};
use core::ptr::null_mut;

use wdk_sys::ntddk::{
    ExAllocatePool2, ExFreePoolWithTag, IoAllocateMdl, IoFreeMdl, KeQueryPerformanceCounter, MmBuildMdlForNonPagedPool,
};
use wdk_sys::{
    _WDF_MEMORY_DESCRIPTOR_TYPE, LARGE_INTEGER, NTSTATUS, PAGE_SIZE, PVOID, STATUS_INSUFFICIENT_RESOURCES,
    STATUS_INVALID_PARAMETER, ULONG, WDF_MEMORY_DESCRIPTOR, WDF_TIMER_CONFIG, WDFSPINLOCK, WDFTIMER,
    call_unsafe_wdf_function_binding,
};

use crate::acx::{ACX_RTPACKET, ACXDATAFORMAT, ACXSTREAM, PACX_RTPACKET, acx_call};
use crate::wdf::{attributes_parent, check};
use audio_driver_proto::Format;

pub const POOL_TAG: ULONG = u32::from_le_bytes(*b"BCau");
/// POOL_FLAG_NON_PAGED (wdm.h; a 64-bit constant bindgen leaves out). The
/// memory is zeroed and not executable.
const POOL_FLAG_NON_PAGED: u64 = 0x40;
/// Far above any real packet; keeps sizes away from the 32-bit limit
pub const MAX_PACKET_BYTES: ULONG = 16 * 1024 * 1024;
/// How often the streams look while the cable waits for a late program, in
/// 100 ns units
pub const WAITING_EVERY: u64 = 10_000;

/// The performance counter
pub fn now() -> u64 {
    // SAFETY: callable at any IRQL; the frequency is optional.
    unsafe { KeQueryPerformanceCounter(null_mut()).QuadPart }.cast_unsigned()
}

pub fn frequency() -> u64 {
    let mut frequency = LARGE_INTEGER::default();
    // SAFETY: `frequency` is valid for the call, which always sets it.
    unsafe {
        KeQueryPerformanceCounter(&mut frequency);
        frequency.QuadPart.cast_unsigned()
    }
}

/// # Safety
/// `stream` is live, at PASSIVE_LEVEL.
pub unsafe fn create_lock(stream: ACXSTREAM) -> Result<WDFSPINLOCK, NTSTATUS> {
    let mut attributes = attributes_parent(stream.cast());
    let mut lock: WDFSPINLOCK = null_mut();
    // SAFETY: all pointers are valid for the call.
    check(unsafe { call_unsafe_wdf_function_binding!(WdfSpinLockCreate, &mut attributes, &mut lock) })?;
    Ok(lock)
}

/// # Safety
/// `stream` is live, at PASSIVE_LEVEL.
pub unsafe fn create_timer(stream: ACXSTREAM, function: unsafe extern "C" fn(WDFTIMER)) -> Result<WDFTIMER, NTSTATUS> {
    let mut config = WDF_TIMER_CONFIG {
        Size: size_of::<WDF_TIMER_CONFIG>() as ULONG,
        EvtTimerFunc: Some(function),
        // Expires at most about a millisecond late, and never early
        UseHighResolutionTimer: 1,
        ..Default::default()
    };
    let mut attributes = attributes_parent(stream.cast());
    let mut timer: WDFTIMER = null_mut();
    // SAFETY: all pointers are valid for the call.
    check(unsafe { call_unsafe_wdf_function_binding!(WdfTimerCreate, &mut config, &mut attributes, &mut timer) })?;
    Ok(timer)
}

/// Sets a stream's timer, `wait` 100 ns units from now.
///
/// # Safety
/// `timer` is live, at IRQL <= DISPATCH_LEVEL.
pub unsafe fn set_timer(timer: WDFTIMER, wait: u64) {
    // SAFETY: guaranteed by the caller; a negative time is relative. The
    // call returns whether the timer was already set, which makes no
    // difference.
    let _ = unsafe { call_unsafe_wdf_function_binding!(WdfTimerStart, timer, -wait.cast_signed()) };
}

/// Stops a stream's timer and waits for its function to return.
///
/// # Safety
/// `timer` is live, at PASSIVE_LEVEL, and the caller holds no lock the
/// timer's function takes.
pub unsafe fn stop_timer(timer: WDFTIMER) {
    // SAFETY: guaranteed by the caller. Whether the timer was still set does
    // not matter.
    let _ = unsafe { call_unsafe_wdf_function_binding!(WdfTimerStop, timer, 1) };
}

/// The format of a new stream.
///
/// # Safety
/// `format` is live.
pub unsafe fn format_of(format: ACXDATAFORMAT) -> Format {
    // SAFETY: guaranteed by the caller.
    unsafe {
        Format {
            sample_rate: acx_call!(AcxDataFormatGetSampleRate(format)),
            channels: acx_call!(AcxDataFormatGetChannelsCount(format)),
            container_bits: acx_call!(AcxDataFormatGetBitsPerSample(format)) as u16,
            valid_bits: acx_call!(AcxDataFormatGetValidBitsPerSample(format)) as u16,
        }
    }
}

/// Allocates the packets as ACX maps them into the audio engine: each in
/// whole pages of its own, so that no other kernel memory is mapped with
/// them. The first packet ends where its pages end and the second starts
/// where its pages start, so the two are contiguous in the mapping.
///
/// # Safety
/// At PASSIVE_LEVEL; `bytes` is not 0 and at most [`MAX_PACKET_BYTES`].
pub unsafe fn allocate(count: ULONG, bytes: ULONG) -> Result<PACX_RTPACKET, NTSTATUS> {
    let pages = bytes.next_multiple_of(PAGE_SIZE);
    // ACX maps a single packet twice in a row, which needs whole pages
    if !matches!((count, pages == bytes), (2, _) | (1, true)) {
        return Err(STATUS_INVALID_PARAMETER);
    }
    // SAFETY: at PASSIVE_LEVEL.
    let array: PACX_RTPACKET =
        unsafe { ExAllocatePool2(POOL_FLAG_NON_PAGED, u64::from(count) * size_of::<ACX_RTPACKET>() as u64, POOL_TAG) }
            .cast();
    if array.is_null() {
        return Err(STATUS_INSUFFICIENT_RESOURCES);
    }
    for i in 0..count {
        let offset = if i == 0 { pages - bytes } else { 0 };
        // SAFETY: the array has `count` entries, zeroed by the allocation,
        // so free() skips the ones not reached here.
        unsafe {
            let Some(buffer) = allocate_pages(pages) else {
                free(array, count);
                return Err(STATUS_INSUFFICIENT_RESOURCES);
            };
            array.add(i as usize).write(ACX_RTPACKET {
                RtPacketBuffer: buffer,
                RtPacketOffset: offset,
                RtPacketSize: bytes,
                ..ACX_RTPACKET::init()
            });
        }
    }
    Ok(array)
}

/// Zeroed pages with the MDL that describes them (WDF_MEMORY_DESCRIPTOR_INIT_MDL)
///
/// # Safety
/// At PASSIVE_LEVEL; `bytes` is a multiple of the page size.
unsafe fn allocate_pages(bytes: ULONG) -> Option<WDF_MEMORY_DESCRIPTOR> {
    // SAFETY: guaranteed by the caller. Pool allocations of a page or more
    // start on a page boundary.
    let buffer: PVOID = unsafe { ExAllocatePool2(POOL_FLAG_NON_PAGED, u64::from(bytes), POOL_TAG) };
    if buffer.is_null() {
        return None;
    }
    // SAFETY: the buffer is non-paged pool of this length.
    let mdl = unsafe { IoAllocateMdl(buffer, bytes, 0, 0, null_mut()) };
    if mdl.is_null() {
        // SAFETY: allocated above with this tag.
        unsafe { ExFreePoolWithTag(buffer, POOL_TAG) };
        return None;
    }
    // SAFETY: the MDL describes the non-paged buffer. A zeroed descriptor
    // is valid; the MDL member is the one its type names.
    unsafe {
        MmBuildMdlForNonPagedPool(mdl);
        let mut descriptor: WDF_MEMORY_DESCRIPTOR = zeroed();
        descriptor.Type = _WDF_MEMORY_DESCRIPTOR_TYPE::WdfMemoryDescriptorTypeMdl;
        descriptor.u.MdlType.Mdl = mdl;
        descriptor.u.MdlType.BufferLength = bytes;
        Some(descriptor)
    }
}

/// Where a packet starts. The MDL of non-paged pool carries the buffer's
/// address (MmGetMdlVirtualAddress).
///
/// # Safety
/// `packet` comes from allocate() and is not freed.
unsafe fn address(packet: &ACX_RTPACKET) -> *mut u8 {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let mdl = packet.RtPacketBuffer.u.MdlType.Mdl;
        (*mdl).StartVa.cast::<u8>().add((*mdl).ByteOffset as usize + packet.RtPacketOffset as usize)
    }
}

/// Where the packets start; null for the second one of a single packet.
///
/// # Safety
/// `array` comes from allocate() with this `count` and is not freed.
pub unsafe fn addresses(array: PACX_RTPACKET, count: ULONG) -> [*mut u8; 2] {
    let mut addresses = [null_mut(); 2];
    for (i, place) in addresses.iter_mut().enumerate().take(count as usize) {
        // SAFETY: the array has `count` entries, at most 2, all filled in.
        *place = unsafe { address(&*array.add(i)) };
    }
    addresses
}

/// # Safety
/// `array` comes from allocate() with this `count` and is not used again.
pub unsafe fn free(array: PACX_RTPACKET, count: ULONG) {
    for i in 0..count as usize {
        // SAFETY: every entry is zeroed or holds an MDL of allocate_pages();
        // the MDL of non-paged pool carries the buffer's address
        // (MmGetMdlVirtualAddress).
        unsafe {
            let mdl = (*array.add(i)).RtPacketBuffer.u.MdlType.Mdl;
            if !mdl.is_null() {
                let buffer: PVOID = (*mdl).StartVa.byte_add((*mdl).ByteOffset as usize);
                IoFreeMdl(mdl);
                ExFreePoolWithTag(buffer, POOL_TAG);
            }
        }
    }
    // SAFETY: allocated by allocate() with this tag.
    unsafe { ExFreePoolWithTag(array.cast(), POOL_TAG) };
}
