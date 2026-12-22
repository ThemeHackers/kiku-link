//! The WinUSB link: nusb for enumeration, control, bulk and interrupt
//! transfers; win-sys for the isochronous pipes and raw control transfers
//! on nusb's WinUSB handle.

use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use nusb::descriptors::{ConfigurationDescriptor, DeviceDescriptor, InterfaceDescriptor};
use nusb::transfer::{Buffer, BulkOrInterrupt, Completion, ControlIn, ControlOut, EndpointDirection, TransferError};
use nusb::transfer::{Bulk, In, Interrupt, Out};
use nusb::{Device, DeviceInfo, Endpoint, Interface, MaybeFuture, Speed};
use win_sys::usb_isoch::{self, IsochIn, IsochOut, PipeInfo, WaitHandle, Win32Error};

use super::{
    FoundDevice, IsochInStream, IsochOutStream, LinkDevice, LinkError, LinkInterface, LinkMethod, LinkPipe, UsbLink,
};
use crate::usb::UsbCandidate;

impl From<nusb::Error> for LinkError {
    fn from(e: nusb::Error) -> LinkError {
        LinkError {
            refusal: e.kind().into(),
            code: e.os_error(),
            mismatch: None,
            message: e.to_string(),
            detail: format!("{e:?}"),
        }
    }
}

/// Threads of the private completion pool ([`set_completion_pool`])
const COMPLETION_THREADS: u32 = 2;

/// Whether the completions of WinUSB adapters opened from now on run on a
/// private pool of [`COMPLETION_THREADS`] threads at the transport threads'
/// priority (`on`, [`crate::thread_priority`]: MMCSS "Pro Audio" in the
/// core) or on Windows' default thread pool, as nusb does upstream.
/// Adapters already open keep theirs; the next open of the adapter takes
/// the new choice.
///
/// Why: nusb receives each completion (Number Of Completed Packets among
/// them) on a thread-pool thread, which then wakes the transport thread.
/// The default pool's threads run at normal priority. Measured on
/// 2026-12-22 in the driver test VM (full-speed adapter, 4 vCPUs, 8 busy
/// processes at normal priority, 3 runs of 5000 HCI commands each), the
/// command round trip was avg 5.41 to 5.46 ms, p99 7.86 to 7.92 ms on the
/// default pool, and avg 2.97 to 3.05 ms, p99 4.31 to 4.54 ms on the
/// private pool (idle: about 2.8 ms both). The hop from the pool's
/// callback to the transport thread stayed below 1.1 ms either way, so the
/// delay is in waking a default-pool thread (hci-transport's
/// winusb_link_timing example; nusb's SOURCE.txt).
pub fn set_completion_pool(on: bool) {
    let pool = nusb::io_pool::PrivatePool { threads: COMPLETION_THREADS, on_thread: completion_thread };
    nusb::io_pool::set(on.then_some(pool));
}

/// A thread of the private completion pool: the transport threads'
/// priority, kept for as long as the thread lives (the pool's threads live
/// as long as the process). False: it could not be raised, so the pool is
/// not used.
fn completion_thread() -> bool {
    let Some(guard) = crate::thread_priority("USB completion thread") else { return false };
    // The core's hook hands back its MMCSS registration, None when that
    // failed; any other guard counts as raised
    let raised = guard.downcast_ref::<Option<win_sys::mmcss::MmcssGuard>>().is_none_or(Option::is_some);
    std::mem::forget(guard);
    raised
}

/// Logs where the completions of the adapter just opened run
fn log_completion_pool() {
    static FALLBACK_LOGGED: AtomicBool = AtomicBool::new(false);
    match nusb::io_pool::last_open() {
        nusb::io_pool::PoolUse::Private(n) => {
            tracing::info!("USB: WinUSB completions on {n} audio-priority threads");
        }
        nusb::io_pool::PoolUse::Fallback => {
            if !FALLBACK_LOGGED.swap(true, Ordering::AcqRel) {
                tracing::warn!(
                    target: "hci",
                    "USB: the audio-priority completion threads could not be set up; WinUSB completions use Windows' default thread pool"
                );
            }
        }
        nusb::io_pool::PoolUse::Default => tracing::debug!("USB: WinUSB completions on Windows' default thread pool"),
    }
}

/// Adapters on WinUSB
#[derive(Debug, Clone, Copy, Default)]
pub struct WinUsbLink;

impl UsbLink for WinUsbLink {
    type Token = DeviceInfo;
    type Device = Device;

    fn method(&self) -> LinkMethod {
        LinkMethod::WinUsb
    }

    fn driver_name(&self) -> &'static str {
        "WinUSB"
    }

    fn accepts(&self, candidate: &UsbCandidate) -> bool {
        candidate.winusb()
    }

    fn list(&self) -> Result<Vec<FoundDevice<DeviceInfo>>, String> {
        let devices = nusb::list_devices().wait().map_err(|e| e.to_string())?;
        Ok(devices
            .map(|info| FoundDevice {
                vid: info.vendor_id(),
                pid: info.product_id(),
                instance_id: info.instance_id().to_string_lossy().into_owned(),
                driver: info.driver().map(str::to_owned),
                product: info.product_string().map(str::to_owned),
                class: (info.class(), info.subclass(), info.protocol()),
                interfaces: info
                    .interfaces()
                    .map(|i| (i.interface_number(), i.class(), i.subclass(), i.protocol()))
                    .collect(),
                location: format!("bus {:?}, port chain {:?}", info.bus_id(), info.port_chain()),
                token: info,
            })
            .collect())
    }

    fn open(&self, device: &FoundDevice<DeviceInfo>) -> Result<Device, LinkError> {
        Ok(device.token.open().wait()?)
    }
}

impl LinkDevice for Device {
    type Interface = Interface;

    fn device_descriptor(&self) -> DeviceDescriptor {
        Device::device_descriptor(self)
    }

    fn speed(&self) -> Option<Speed> {
        Device::speed(self)
    }

    fn active_configuration(&self) -> Result<ConfigurationDescriptor<'_>, String> {
        Device::active_configuration(self).map_err(|e| e.to_string())
    }

    fn configurations(&self) -> Vec<ConfigurationDescriptor<'_>> {
        Device::configurations(self).collect()
    }

    fn claim_interface(&self, number: u8) -> Result<Interface, LinkError> {
        let interface = Device::claim_interface(self, number).wait()?;
        // The first claim opens nusb's handle and picks its completion pool
        if number == 0 {
            log_completion_pool();
        }
        Ok(interface)
    }
}

impl LinkInterface for Interface {
    type InterruptIn = Endpoint<Interrupt, In>;
    type InterruptOut = Endpoint<Interrupt, Out>;
    type BulkIn = Endpoint<Bulk, In>;
    type BulkOut = Endpoint<Bulk, Out>;
    type IsochIn = IsochIn;
    type IsochOut = IsochOut;

    fn descriptors(&self) -> Vec<InterfaceDescriptor<'_>> {
        Interface::descriptors(self).collect()
    }

    fn alt_setting(&self) -> u8 {
        self.get_alt_setting()
    }

    fn set_alt_setting(&self, alt: u8) -> Result<(), LinkError> {
        Ok(Interface::set_alt_setting(self, alt).wait()?)
    }

    fn interrupt_in(&self, address: u8) -> Result<Self::InterruptIn, LinkError> {
        Ok(self.endpoint::<Interrupt, In>(address)?)
    }

    fn interrupt_out(&self, address: u8) -> Result<Self::InterruptOut, LinkError> {
        Ok(self.endpoint::<Interrupt, Out>(address)?)
    }

    fn bulk_in(&self, address: u8) -> Result<Self::BulkIn, LinkError> {
        Ok(self.endpoint::<Bulk, In>(address)?)
    }

    fn bulk_out(&self, address: u8) -> Result<Self::BulkOut, LinkError> {
        Ok(self.endpoint::<Bulk, Out>(address)?)
    }

    fn control_in(&self, request: ControlIn, timeout: Duration) -> Result<Vec<u8>, TransferError> {
        Interface::control_in(self, request, timeout).wait()
    }

    fn control_out(&self, request: ControlOut<'_>, timeout: Duration) -> Result<(), TransferError> {
        Interface::control_out(self, request, timeout).wait()
    }

    fn control_out_raw(&self, setup: [u8; 8], data: &[u8], timeout: Duration) -> Result<u32, Win32Error> {
        // nusb cannot send these: WinUSB gets the SETUP packet as it is
        win_sys::usb_control::control_out_raw(self, setup, data, timeout)
    }

    fn isoch_pipes(&self, alt: u8) -> Result<Vec<PipeInfo>, Win32Error> {
        usb_isoch::pipes(self, alt)
    }

    fn isoch_in(&self, pipe: u8, transfers: usize, packets: usize, packet_len: usize) -> Result<IsochIn, Win32Error> {
        IsochIn::new(self, pipe, transfers, packets, packet_len)
    }

    fn isoch_out(&self, pipe: u8, slots: usize, slot_len: usize) -> Result<IsochOut, Win32Error> {
        IsochOut::new(self, pipe, slots, slot_len)
    }
}

impl<T: BulkOrInterrupt + Send + 'static, D: EndpointDirection + Send + 'static> LinkPipe for Endpoint<T, D> {
    fn address(&self) -> u8 {
        self.endpoint_address()
    }

    fn max_packet_size(&self) -> usize {
        Endpoint::max_packet_size(self)
    }

    fn pending(&self) -> usize {
        Endpoint::pending(self)
    }

    fn submit(&mut self, buffer: Buffer) {
        Endpoint::submit(self, buffer)
    }

    fn cancel_all(&mut self) {
        Endpoint::cancel_all(self)
    }

    fn wait_next_complete(&mut self, timeout: Duration) -> Option<Completion> {
        Endpoint::wait_next_complete(self, timeout)
    }

    fn poll_next_complete(&mut self, cx: &mut Context<'_>) -> Poll<Completion> {
        Endpoint::poll_next_complete(self, cx)
    }

    fn clear_halt(&mut self) -> Result<(), LinkError> {
        Ok(Endpoint::clear_halt(self).wait()?)
    }
}

impl IsochInStream for IsochIn {
    fn transfers(&self) -> usize {
        IsochIn::transfers(self)
    }

    fn submit(&mut self, slot: usize, continue_stream: bool) -> Result<(), Win32Error> {
        IsochIn::submit(self, slot, continue_stream)
    }

    fn wait_handle(&self, slot: usize) -> WaitHandle<'_> {
        IsochIn::wait_handle(self, slot)
    }

    fn complete(&mut self, slot: usize) -> Option<Result<(), Win32Error>> {
        IsochIn::complete(self, slot)
    }

    fn packets(&self, slot: usize) -> Vec<Result<&[u8], i32>> {
        IsochIn::packets(self, slot)
    }

    fn abort(&mut self) -> bool {
        IsochIn::abort(self)
    }
}

impl IsochOutStream for IsochOut {
    fn slots(&self) -> usize {
        IsochOut::slots(self)
    }

    fn submit(&mut self, slot: usize, data: &[u8], continue_stream: bool) -> Result<(), Win32Error> {
        IsochOut::submit(self, slot, data, continue_stream)
    }

    fn wait_handle(&self, slot: usize) -> WaitHandle<'_> {
        IsochOut::wait_handle(self, slot)
    }

    fn complete(&mut self, slot: usize) -> Option<Result<u32, Win32Error>> {
        IsochOut::complete(self, slot)
    }

    fn abort(&mut self) -> bool {
        IsochOut::abort(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_a_priority_hook_the_completion_threads_are_not_raised() {
        // No core installed the hook (this test binary): the pool would run
        // at normal priority, so it is not used
        assert!(crate::THREAD_PRIORITY_HOOK.get().is_none());
        assert!(!completion_thread());
    }
}
