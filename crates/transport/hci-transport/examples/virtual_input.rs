//! The virtual input devices, for a look at what Windows makes of them
//! (needs usbip-win2): an Xbox 360 controller whose A button and left stick
//! change every half second, and a HID gamepad that does the same and
//! answers a feature report. Prints what Windows sends them.
//!
//! `cargo run -p hci-transport --example virtual_input -- <seconds>`

#[cfg(windows)]
fn main() {
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use hci_transport::usb_device::{FromHost, Shape, UsbDevice};

    // Report 1: eight buttons and two axes; 2: a feature; 3: an output
    const GAMEPAD: &[u8] = &[
        0x05, 0x01, 0x09, 0x05, 0xA1, 0x01, 0x85, 0x01, 0x05, 0x09, 0x19, 0x01, 0x29, 0x08, 0x15, 0x00, 0x25, 0x01,
        0x75, 0x01, 0x95, 0x08, 0x81, 0x02, 0x05, 0x01, 0x09, 0x30, 0x09, 0x31, 0x26, 0xFF, 0x00, 0x75, 0x08, 0x95,
        0x02, 0x81, 0x02, 0x06, 0x00, 0xFF, 0x85, 0x02, 0x09, 0x01, 0x95, 0x04, 0xB1, 0x02, 0x85, 0x03, 0x09, 0x02,
        0x95, 0x4D, 0x91, 0x02, 0xC0,
    ];
    let seconds = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(30);
    let pad = UsbDevice::start(Shape::Xbox360, Box::new(|sent| println!("xbox360: {sent:02X?}")));
    let asked = Arc::new(Mutex::new(Vec::new()));
    let a = asked.clone();
    let shape = Shape::Hid { vendor: 0xFFFF, product: 0x0001, version: 0x0100, descriptor: GAMEPAD.to_vec() };
    let hid = UsbDevice::start(
        shape,
        Box::new(move |sent| {
            println!("hid: {sent:02X?}");
            if let FromHost::GetFeature(id) = sent {
                a.lock().unwrap().push(id);
            }
        }),
    );
    let (Some(pad), Some(hid)) = (pad, hid) else { return println!("usbip-win2 is missing") };
    let (start, mut step) = (Instant::now(), 0);
    let mut live = (false, false);
    while start.elapsed() < Duration::from_secs(seconds) {
        for id in asked.lock().unwrap().drain(..) {
            hid.feature(id, Some(&[id, 0xDE, 0xAD, 0xBE, 0xEF]));
        }
        let half_seconds = start.elapsed().as_millis() / 500;
        if half_seconds != step {
            step = half_seconds;
            let on = step % 2 == 1;
            let mut report = [0; 20];
            report[1] = 20;
            (report[3], report[7]) = if on { (0x10, 0x40) } else { (0, 0) };
            pad.push(&report);
            hid.push(&[1, u8::from(on), if on { 0xFF } else { 0x80 }, 0x80]);
        }
        let now = (pad.live(), hid.live());
        if now != live {
            live = now;
            println!("{:.1} s: read by Windows: xbox360 {}, hid {}", start.elapsed().as_secs_f32(), now.0, now.1);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(not(windows))]
fn main() {}
