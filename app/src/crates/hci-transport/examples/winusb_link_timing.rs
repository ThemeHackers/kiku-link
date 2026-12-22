//! How late completions are picked up on the WinUSB link, the counterpart
//! of driver_link_timing: the transport opens the adapter on WinUSB (as the
//! core does), sends HCI commands one after the other and reads their
//! Command Complete events. Run it only in a test VM or on a test PC, with
//! the adapter on WinUSB and nothing else holding it.
//!
//! ```text
//! winusb_link_timing [commands] [priority | normal | pool]
//! ```
//!
//! `priority` (the default): the transport threads take MMCSS "Pro Audio",
//! as in the service; `normal`: they keep normal priority. nusb's
//! completions arrive on the process's default thread pool. `pool`: as
//! `priority`, and nusb's completions run on the private pool of
//! audio-priority threads the core uses by default
//! (hci_transport::usb_link::winusb::set_completion_pool).
//!
//! Prints, numbers only:
//! - the round trip of each command (send to its Command Complete reaching
//!   the consumer)
//! - per endpoint, the hop from nusb's thread-pool callback to the thread
//!   that took the completion (nusb::timing): endpoint 0x00 is the control
//!   transfer of each command, taken by the command writer; the interrupt
//!   IN endpoint carries the events, taken by the event reader
//!
//! What happens before the thread-pool callback runs (the USB stack
//! completing the transfer, the I/O completion port, a pool thread
//! waking) is not visible from user mode and is not measured.

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use btstack_sys::consts::{HCI_COMMAND_DATA_PACKET, HCI_EVENT_PACKET};
use btstack_sys::{HciBackend, Upstream, UpstreamTap};
use hci_transport::usb::{UsbSelector, UsbTransport};
use hci_transport::usb_link::winusb::WinUsbLink;

#[derive(Default)]
struct Events {
    /// Command Complete events seen
    complete: Mutex<u64>,
    arrived: Condvar,
}

impl UpstreamTap for Events {
    fn deliver(&self, packet_type: u8, packet: &[u8]) {
        if packet_type == HCI_EVENT_PACKET && packet.first() == Some(&0x0E) {
            *self.complete.lock().unwrap() += 1;
            self.arrived.notify_all();
        }
    }
}

impl Events {
    fn wait_for(&self, n: u64) -> bool {
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut c = self.complete.lock().unwrap();
        while *c < n {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            c = self.arrived.wait_timeout(c, left).unwrap().0;
        }
        true
    }
}

fn pro_audio(_thread: &'static str) -> Box<dyn std::any::Any> {
    Box::new(win_sys::mmcss::MmcssGuard::register(win_sys::mmcss::MmcssTask::ProAudio).ok())
}

/// "n, avg, p50, p99, max" of `samples` in ms
fn spread(samples: &mut [Duration]) -> String {
    if samples.is_empty() {
        return "no samples".into();
    }
    samples.sort();
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    let at = |q: f64| samples[((samples.len() - 1) as f64 * q).round() as usize];
    let avg = samples.iter().sum::<Duration>() / samples.len() as u32;
    format!(
        "{} samples, avg {:.3} ms, p50 {:.3} ms, p99 {:.3} ms, max {:.3} ms",
        samples.len(),
        ms(avg),
        ms(at(0.5)),
        ms(at(0.99)),
        ms(samples[samples.len() - 1])
    )
}

fn main() {
    let mut args = std::env::args().skip(1);
    let commands: u64 = args.next().and_then(|s| s.parse().ok()).unwrap_or(500);
    let mode = args.next().unwrap_or_else(|| "priority".into());
    let priority = mode != "normal";
    hci_transport::usb_link::winusb::set_completion_pool(mode == "pool");
    let _main = priority.then(|| {
        hci_transport::set_thread_priority_hook(pro_audio);
        pro_audio("main")
    });

    let events = Arc::new(Events::default());
    let mut usb = UsbTransport::with_link(WinUsbLink, UsbSelector::default());
    if let Err(e) = usb.open(Upstream::for_test(events.clone())) {
        println!("FAIL  open: {e}");
        std::process::exit(1);
    }
    println!(
        "WinUSB, transport threads at {} priority, completions on the {} pool",
        if priority { "Pro Audio" } else { "normal" },
        match nusb::io_pool::last_open() {
            nusb::io_pool::PoolUse::Private(_) => "private Pro Audio",
            nusb::io_pool::PoolUse::Fallback => "default (private pool failed)",
            nusb::io_pool::PoolUse::Default => "default",
        }
    );
    nusb::timing::start();
    let started = Instant::now();
    let mut round_trips = Vec::with_capacity(commands as usize);
    let mut failed = 0u64;
    for i in 1..=commands {
        // Read Local Version Information
        while !usb.can_send(HCI_COMMAND_DATA_PACKET) {
            std::thread::sleep(Duration::from_micros(200));
        }
        let at = Instant::now();
        usb.send(HCI_COMMAND_DATA_PACKET, &[0x01, 0x10, 0x00]);
        if !events.wait_for(i) {
            failed += 1;
            break;
        }
        round_trips.push(at.elapsed());
    }
    let elapsed = started.elapsed();
    let hops = nusb::timing::stop();
    usb.close();
    println!("{commands} commands in {:.0} ms, {failed} without an answer", elapsed.as_secs_f64() * 1000.0);
    println!("round trip: {}", spread(&mut round_trips));
    let mut endpoints: Vec<u8> = hops.iter().map(|(e, _)| *e).collect();
    endpoints.sort_unstable();
    endpoints.dedup();
    for e in endpoints {
        let mut d: Vec<Duration> =
            hops.iter().filter(|(x, _)| *x == e).map(|(_, us)| Duration::from_micros(u64::from(*us))).collect();
        println!("callback to taker, endpoint 0x{e:02x}: {}", spread(&mut d));
    }
    std::process::exit(i32::from(failed > 0));
}
