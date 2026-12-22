//! How late the driver link picks up event reads on a real adapter: the
//! transport opens the adapter on BlueCaster's own driver (as the service
//! does), sends HCI commands one after the other and reads their Command
//! Complete events. With a driver of protocol 1.1 the link measures each
//! read's pickup ([`take_read_timing`]). Run it only in the driver's test VM
//! or on a test PC, elevated, with the adapter bound to the driver and
//! nothing else holding it.
//!
//! ```text
//! driver_link_timing [commands] [priority | normal | old]
//! ```
//!
//! `priority` (the default): the pipe and
//! transport threads take MMCSS "Pro Audio", as in the service; `normal`:
//! they keep normal priority, for comparison; `old`: only the transport
//! threads take it, the pipe threads stay normal (the link before its pipe
//! threads took the hook). Prints numbers only.

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use btstack_sys::consts::{HCI_COMMAND_DATA_PACKET, HCI_EVENT_PACKET};
use btstack_sys::{HciBackend, Upstream, UpstreamTap};
use hci_transport::usb::{UsbSelector, UsbTransport};
use hci_transport::usb_link::driver::{DriverLink, ReadTiming, SystemPort, take_read_timing};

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

/// As [`pro_audio`], but the driver link's pipe threads stay normal
fn pro_audio_but_pipes(thread: &'static str) -> Box<dyn std::any::Any> {
    if thread == "USB driver pipe" { Box::new(()) } else { pro_audio(thread) }
}

/// "n, avg, p50, p99, max" of samples in ms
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

fn show(what: &str, t: Option<ReadTiming>) {
    match t {
        Some(t) => println!(
            "{what}: {} reads, picked up avg {:.3} ms, max {:.3} ms, pipe thread max {:.3} ms",
            t.reads,
            t.avg.as_secs_f64() * 1000.0,
            t.max.as_secs_f64() * 1000.0,
            t.pipe_max.as_secs_f64() * 1000.0
        ),
        None => println!("{what}: no timed reads (nothing read, or a driver before protocol 1.1)"),
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let commands: u64 = args.next().and_then(|s| s.parse().ok()).unwrap_or(500);
    let mode = args.next().unwrap_or_else(|| "priority".into());
    let priority = mode != "normal";
    let _main = priority.then(|| {
        hci_transport::set_thread_priority_hook(if mode == "old" { pro_audio_but_pipes } else { pro_audio });
        pro_audio("main")
    });

    let events = Arc::new(Events::default());
    let link = DriverLink::<SystemPort>::default();
    let mut usb = UsbTransport::with_link(link, UsbSelector::default());
    if let Err(e) = usb.open(Upstream::for_test(events.clone())) {
        println!("FAIL  open: {e}");
        std::process::exit(1);
    }
    println!(
        "threads at {} priority",
        match mode.as_str() {
            "normal" => "normal",
            "old" => "Pro Audio but the pipe threads at normal",
            _ => "Pro Audio",
        }
    );
    let _ = take_read_timing();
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
    let (event_reads, acl_reads) = take_read_timing();
    usb.close();
    println!("{commands} commands in {:.0} ms, {failed} without an answer", elapsed.as_secs_f64() * 1000.0);
    println!("round trip: {}", spread(&mut round_trips));
    show("event reads", event_reads);
    show("ACL reads", acl_reads);
    std::process::exit(i32::from(failed > 0 || event_reads.is_none()));
}
