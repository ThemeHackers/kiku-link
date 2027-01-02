//! BlueCasterAudio: a virtual audio cable, a KMDF driver built on
//! Microsoft's Audio Class Extensions (ACX).
//!
//! Every cable is a device of its own: a speaker, a microphone that records
//! what the speaker plays, and a private device that hands the same audio to
//! one program without the audio engine. README.md, "Status", says what was
//! tested; docs/virtual-audio-driver-dev.md has the design.
//!
//! Modules:
//! - [`device`]: device add, hardware prepare and release
//! - [`endpoint`]: the speaker and the microphone: circuits, pins, new streams
//! - [`interface`]: how Windows tells the ends of all cables apart
//! - [`stream`]: a playing stream: states, position and packet timer
//! - [`capture`]: a recording stream
//! - [`packets`]: the buffers Windows shares with both
//! - [`cable`]: the way from the playing to the recording streams
//! - [`reader`]: the private device a program reads the audio from
//! - [`format`]: audio formats and kernel streaming GUIDs
//! - [`acx`], [`wdf`]: the two frameworks from Rust

#![cfg_attr(not(test), no_std)]
#![deny(unsafe_op_in_unsafe_fn, clippy::undocumented_unsafe_blocks)]

// Test code (only ever checked, by clippy) uses std, which has its own
#[cfg(not(test))]
extern crate wdk_panic;

use core::mem::size_of;
use core::ptr::null_mut;

#[cfg(not(test))]
use wdk_alloc::WdkAllocator;
use wdk_sys::{
    DRIVER_OBJECT, NTSTATUS, PCUNICODE_STRING, ULONG, WDF_DRIVER_CONFIG, WDFDRIVER, call_unsafe_wdf_function_binding,
};

mod acx;
mod cable;
mod capture;
mod device;
mod endpoint;
mod format;
mod interface;
mod packets;
mod reader;
mod stream;
mod volume;
mod wdf;

use acx::{ACX_DRIVER_CONFIG, acx_call};

// The driver allocates nothing through Rust's allocator, but a global
// allocator must exist for `alloc` users in the dependencies
#[cfg(not(test))]
#[global_allocator]
static GLOBAL_ALLOCATOR: WdkAllocator = WdkAllocator;

/// DriverEntry: registers the driver with WDF and ACX
///
/// # Safety
/// Called by the kernel once, with valid pointers.
#[unsafe(export_name = "DriverEntry")]
pub unsafe extern "system" fn driver_entry(driver: &mut DRIVER_OBJECT, registry_path: PCUNICODE_STRING) -> NTSTATUS {
    let mut config = WDF_DRIVER_CONFIG {
        Size: size_of::<WDF_DRIVER_CONFIG>() as ULONG,
        EvtDriverDeviceAdd: Some(device::evt_device_add),
        ..Default::default()
    };
    let mut handle: WDFDRIVER = null_mut();
    // SAFETY: driver and registry_path come from the kernel; config and
    // handle are valid for the call; no driver attributes.
    let created = unsafe {
        call_unsafe_wdf_function_binding!(
            WdfDriverCreate,
            driver as wdk_sys::PDRIVER_OBJECT,
            registry_path,
            null_mut(),
            &mut config,
            &mut handle
        )
    };
    if created < 0 {
        return created;
    }
    let mut acx_config = ACX_DRIVER_CONFIG::init();
    // SAFETY: the WDF driver exists; the config is valid for the call.
    unsafe { acx_call!(AcxDriverInitialize(handle, &mut acx_config)) }
}
