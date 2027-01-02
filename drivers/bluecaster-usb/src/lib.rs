//! BlueCasterUsb: a KMDF function driver for one USB Bluetooth adapter, a
//! checked pass-through to its USB pipes for BlueCaster's driver link.
//!
//! Builds with the WDK. The driver has run in a test VM with a real
//! full-speed adapter, but not yet on a physical PC or with a high-speed
//! adapter (see README.md, "Status").
//!
//! The contract with the app is the `driver-proto` crate: device interface,
//! IOCTL codes, request layouts, statuses, and the `check` functions every
//! request passes before the device is touched.
//!
//! Modules:
//! - [`device`]: device add, PnP / power callbacks, interface and pipe table
//! - [`file`]: the open handle (create, cleanup, close)
//! - [`ioctl`]: dispatch, cached facts, interface and pipe operations
//! - [`transfer`]: control and bulk / interrupt transfers, request context
//! - [`isoch`]: isochronous streams
//! - [`driver_logic`] (its own crate, tested without the WDK): status
//!   mapping, descriptor parsing, pipe table, request admission, stream
//!   layout, slot bookkeeping
//! - [`wdf`]: small wrappers over WDF calls

#![no_std]
#![deny(unsafe_op_in_unsafe_fn)]

#[cfg(not(test))]
extern crate wdk_panic;

#[cfg(not(test))]
use wdk_alloc::WdkAllocator;

// The driver allocates nothing through Rust's allocator (WDF objects
// only), but a global allocator must exist for `alloc` users in the
// dependencies.
#[cfg(not(test))]
#[global_allocator]
static GLOBAL_ALLOCATOR: WdkAllocator = WdkAllocator;

mod device;
mod file;
mod ioctl;
mod isoch;
mod transfer;
mod wdf;

use core::mem::size_of;
use core::ptr::null_mut;

use driver_logic::{descriptors, status};
use wdk_sys::{
    DRIVER_OBJECT, NTSTATUS, PCUNICODE_STRING, ULONG, WDF_DRIVER_CONFIG, WDFDRIVER, call_unsafe_wdf_function_binding,
};

/// DriverEntry: registers EvtDriverDeviceAdd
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
    unsafe {
        call_unsafe_wdf_function_binding!(
            WdfDriverCreate,
            driver as wdk_sys::PDRIVER_OBJECT,
            registry_path,
            null_mut(),
            &mut config,
            &mut handle
        )
    }
}
