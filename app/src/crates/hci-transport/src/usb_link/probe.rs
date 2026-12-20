//! What the core asks of an adapter no stack has open, through any link:
//! interface 0's class and HCI endpoints (and so whether another program
//! holds the adapter), and its Bluetooth address. The WinUSB method keeps
//! win-sys' own calls for both (`usb_adapters::enumerate`'s probe and
//! `read_bd_addr`); these do the same for an adapter on BlueCaster's own
//! driver, and their errors read the same: "open failed (error N)" when the
//! adapter could not be opened.

use std::time::{Duration, Instant};

use nusb::descriptors::TransferType;
use nusb::transfer::{Buffer, ControlOut, ControlType, Recipient};
use win_sys::usb_adapters::{InterfaceProbe, READ_BD_ADDR, UsbClass, bd_addr_answer};

use super::driver::DriverLink;
use super::{LinkDevice, LinkInterface, LinkPipe, UsbLink, current_descriptor};

/// How long each read of the event pipe waits (win-sys' read uses the same)
const READ_SLICE: Duration = Duration::from_millis(100);
/// The command's own timeout on the control pipe
const COMMAND_TIMEOUT: Duration = Duration::from_millis(500);

/// The adapter of `instance_id` on `link`, opened
fn open<L: UsbLink>(link: &L, instance_id: &str) -> Result<L::Device, String> {
    let found = link
        .list()?
        .into_iter()
        .find(|d| d.instance_id.eq_ignore_ascii_case(instance_id))
        .ok_or("not on the link's driver")?;
    link.open(&found).map_err(|e| match (e.mismatch, e.code) {
        (Some(m), _) => format!("driver version: {m}"),
        (None, Some(code)) => format!("open failed (error {code})"),
        (None, None) => format!("open failed: {e}"),
    })
}

/// Interface 0 of the adapter: its class and whether it has the HCI
/// endpoints, as win-sys probes a WinUSB adapter
pub fn probe_interface<L: UsbLink>(link: &L, instance_id: &str) -> Result<InterfaceProbe, String> {
    let device = open(link, instance_id)?;
    let interface = device.claim_interface(0).map_err(|e| format!("interface claim failed: {e}"))?;
    let desc = current_descriptor(&interface).ok_or("interface 0 has no descriptor")?;
    let (mut intr_in, mut bulk_in, mut bulk_out) = (false, false, false);
    for ep in desc.endpoints() {
        match (ep.transfer_type(), ep.address() & 0x80 != 0) {
            (TransferType::Interrupt, true) => intr_in = true,
            (TransferType::Bulk, true) => bulk_in = true,
            (TransferType::Bulk, false) => bulk_out = true,
            _ => {}
        }
    }
    Ok(InterfaceProbe {
        class: UsbClass { class: desc.class(), subclass: desc.subclass(), protocol: desc.protocol() },
        num_endpoints: desc.num_endpoints(),
        hci_endpoints: intr_in && bulk_in && bulk_out,
    })
}

/// The adapter's Bluetooth address in the order it is written: one HCI
/// Read_BD_ADDR and its answer, nothing else sent (win-sys' read_bd_addr)
pub fn read_bd_addr<L: UsbLink>(link: &L, instance_id: &str, timeout: Duration) -> Result<[u8; 6], String> {
    let device = open(link, instance_id)?;
    let interface = device.claim_interface(0).map_err(|e| format!("interface claim failed: {e}"))?;
    let events = current_descriptor(&interface)
        .and_then(|d| {
            d.endpoints()
                .find(|e| e.transfer_type() == TransferType::Interrupt && e.address() & 0x80 != 0)
                .map(|e| e.address())
        })
        .ok_or("no event pipe")?;
    let mut pipe = interface.interrupt_in(events).map_err(|e| format!("event pipe: {e}"))?;
    let request = ControlOut {
        control_type: ControlType::Class,
        recipient: Recipient::Device,
        request: 0,
        value: 0,
        index: 0,
        data: &READ_BD_ADDR,
    };
    interface.control_out(request, COMMAND_TIMEOUT).map_err(|e| format!("command not sent ({e:?})"))?;
    let deadline = Instant::now() + timeout;
    let mut stream = Vec::new();
    let len = pipe.max_packet_size().max(64);
    let answer = loop {
        if Instant::now() >= deadline {
            break Err("no answer".to_owned());
        }
        if pipe.pending() == 0 {
            pipe.submit(Buffer::new(len));
        }
        let Some(c) = pipe.wait_next_complete(READ_SLICE) else { continue };
        if c.status.is_err() {
            continue;
        }
        stream.extend_from_slice(&c.buffer[..c.actual_len]);
        if let Some(answer) = bd_addr_answer(&mut stream) {
            break answer.map_err(|status| format!("the controller refused (status 0x{status:02X})"));
        }
    };
    pipe.cancel_all();
    answer
}

/// [`probe_interface`] of an adapter on BlueCaster's own driver
pub fn probe_own_driver(instance_id: &str) -> Result<InterfaceProbe, String> {
    probe_interface(&DriverLink::<super::driver::SystemPort>::default(), instance_id)
}

/// [`read_bd_addr`] of an adapter on BlueCaster's own driver
pub fn read_bd_addr_own_driver(instance_id: &str, timeout: Duration) -> Result<[u8; 6], String> {
    read_bd_addr(&DriverLink::<super::driver::SystemPort>::default(), instance_id, timeout)
}
