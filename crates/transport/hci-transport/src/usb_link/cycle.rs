//! A USB port reset for an adapter no stack has open: Windows handles it as
//! unplugging the adapter and plugging it in again. BlueCaster's own driver
//! does it without administrator rights ([`LinkDevice::cycle_port`]); on
//! WinUSB only the elevated helper can.
//!
//! The driver takes one open at a time, so the stack's transport is closed
//! first. That is so after a failed start, the case this is for: a
//! controller that hangs answers nothing, and the transport has nothing left
//! to do. The reset therefore has an open of its own, in whichever process
//! ran the stack (the core, or a child with a second adapter).
//!
//! The driver answers once the hub has the request. The adapter leaves a
//! moment later, and the caller waits until it is back ([`listed`]).

use super::{LinkDevice, UsbLink};
use crate::usb::OpenRefusal;

/// Resets the USB port of the adapter `instance_id` on `link`. Ok: it is
/// about to leave.
pub fn cycle_port<L: UsbLink>(link: &L, instance_id: &str) -> Result<(), String> {
    let found = link
        .list()?
        .into_iter()
        .find(|d| d.instance_id.eq_ignore_ascii_case(instance_id))
        .ok_or("not on the link's driver")?;
    let device = link.open(&found).map_err(|e| e.to_string())?;
    match device.cycle_port() {
        // It left before the answer came
        Err(e) if e.refusal == OpenRefusal::Disconnected => Ok(()),
        r => r.map_err(|e| e.to_string()),
    }
}

/// Whether the adapter is there and its driver runs it
pub fn listed<L: UsbLink>(link: &L, instance_id: &str) -> bool {
    link.list().is_ok_and(|l| l.iter().any(|d| d.instance_id.eq_ignore_ascii_case(instance_id)))
}

/// [`cycle_port`] of an adapter on BlueCaster's own driver
#[cfg(windows)]
pub fn cycle_own_driver(instance_id: &str) -> Result<(), String> {
    cycle_port(&super::driver::DriverLink::<super::driver::SystemPort>::default(), instance_id)
}

/// [`listed`] on BlueCaster's own driver
#[cfg(windows)]
pub fn own_driver_lists(instance_id: &str) -> bool {
    listed(&super::driver::DriverLink::<super::driver::SystemPort>::default(), instance_id)
}

/// The own driver is a Windows driver: no adapter is on it elsewhere
#[cfg(not(windows))]
pub fn cycle_own_driver(_instance_id: &str) -> Result<(), String> {
    Err("not supported on this system".into())
}

#[cfg(not(windows))]
pub fn own_driver_lists(_instance_id: &str) -> bool {
    false
}
