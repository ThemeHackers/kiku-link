//! What BlueCaster's own USB driver tells of the adapter the core's stack
//! has open, for the Diagnostics page (LinkSample::driver) and the
//! diagnostics text. Numbers only. Read from what the transport keeps: the
//! driver is not asked (hci_transport's driver_facts).
//!
//! Children with an adapter of their own (crate::stack_child) keep theirs to
//! themselves: only this process' adapter is told.

use std::fmt::Write as _;

/// The driver facts of the adapter this process has open; None on WinUSB
/// and without an open adapter
#[cfg(windows)]
pub fn current() -> Option<ipc::DriverFacts> {
    let instance = hci_transport::usb::last_opened_instance()?;
    hci_transport::usb_link::driver::driver_facts(&instance).map(|f| to_ipc(&f))
}

/// The own driver is a Windows driver
#[cfg(not(windows))]
pub fn current() -> Option<ipc::DriverFacts> {
    None
}

/// [`current`] for the adapter `instance_id` alone
pub fn of(instance_id: &str) -> Option<ipc::DriverFacts> {
    let open = hci_transport::usb::last_opened_instance()?;
    open.eq_ignore_ascii_case(instance_id).then(current).flatten()
}

#[cfg(windows)]
fn to_ipc(f: &hci_transport::usb_link::driver::DriverFacts) -> ipc::DriverFacts {
    use hci_transport::usb_link::driver::{DriverStats, ReadTiming, TransferStats};
    let us = |d: std::time::Duration| d.as_secs_f64() * 1e6;
    let reads = |r: ReadTiming| ipc::DriverReads { reads: r.reads, avg_us: us(r.avg), max_us: us(r.max) };
    let transfers = |t: TransferStats| ipc::DriverTransfers {
        completed: t.completed,
        failed: t.failed,
        timed_out: t.timed_out,
        cancelled: t.cancelled,
        bytes: t.bytes,
    };
    let counts = |s: DriverStats| ipc::DriverCounts {
        control: transfers(s.control),
        data_in: transfers(s.pipe_in),
        data_out: transfers(s.pipe_out),
        isoch_in: transfers(s.isoch_in),
        isoch_out: transfers(s.isoch_out),
        isoch_in_packets_failed: s.isoch_in_packets_failed,
        isoch_out_packets_failed: s.isoch_out_packets_failed,
        isoch_reads_lost: s.isoch_reads_lost,
        isoch_gaps: s.isoch_gaps,
        completion_max_us: s.completion_max as f64 / 10.0,
    };
    let v = &f.version;
    let [a, b, c, d] = v.driver_version;
    ipc::DriverFacts {
        version: format!("{a}.{b}.{c}.{d}"),
        protocol_major: v.protocol_major,
        protocol_minor: v.protocol_minor,
        capabilities: v.capabilities,
        event_reads: f.events.map(reads),
        acl_reads: f.acl.map(reads),
        counts: f.stats.map(|s| Box::new(counts(s))),
    }
}

/// The lines of an adapter's block in the diagnostics text
pub(crate) fn text_lines(f: &ipc::DriverFacts) -> Vec<String> {
    let mut lines = vec![format!(
        "Driver in use: {}, protocol {}.{}, capabilities 0x{:x}",
        f.version, f.protocol_major, f.protocol_minor, f.capabilities
    )];
    let reads: Vec<String> = [("event", &f.event_reads), ("ACL", &f.acl_reads)]
        .into_iter()
        .filter_map(|(name, r)| {
            let r = r.as_ref()?;
            Some(format!("{name} avg {:.2} ms, max {:.2} ms ({} reads)", r.avg_us / 1e3, r.max_us / 1e3, r.reads))
        })
        .collect();
    if !reads.is_empty() {
        lines.push(format!("Driver read pick-up delay: {}", reads.join("; ")));
    }
    if let Some(c) = &f.counts {
        let mut s = String::from("Driver counters since the open:");
        let kinds = [
            ("control", &c.control),
            ("data in", &c.data_in),
            ("data out", &c.data_out),
            ("isochronous in", &c.isoch_in),
            ("isochronous out", &c.isoch_out),
        ];
        for (name, t) in kinds {
            // KB: 12 digits of bytes would be masked as an address
            let _ = write!(
                s,
                " {name} {} ({} KB, {} failed, {} timed out, {} cancelled);",
                t.completed,
                t.bytes / 1024,
                t.failed,
                t.timed_out,
                t.cancelled
            );
        }
        let _ = write!(
            s,
            " isochronous packets failed in {} out {}, reads without a good packet {}, gaps {}; \
             longest completion {:.1} us",
            c.isoch_in_packets_failed,
            c.isoch_out_packets_failed,
            c.isoch_reads_lost,
            c.isoch_gaps,
            c.completion_max_us
        );
        lines.push(s);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> ipc::DriverFacts {
        ipc::DriverFacts {
            version: "1.0.3.0".into(),
            protocol_major: 1,
            protocol_minor: 2,
            capabilities: 0x1f,
            event_reads: Some(ipc::DriverReads { reads: 1200, avg_us: 150.0, max_us: 1700.0 }),
            acl_reads: Some(ipc::DriverReads { reads: 7, avg_us: 90.0, max_us: 200.0 }),
            counts: Some(Box::new(ipc::DriverCounts {
                control: ipc::DriverTransfers { completed: 40, bytes: 300, ..Default::default() },
                data_in: ipc::DriverTransfers { completed: 1207, bytes: 9000, cancelled: 2, ..Default::default() },
                data_out: ipc::DriverTransfers {
                    completed: 5000,
                    bytes: 123456789012,
                    failed: 1,
                    ..Default::default()
                },
                isoch_in_packets_failed: 3,
                isoch_gaps: 4,
                completion_max_us: 12.3,
                ..Default::default()
            })),
        }
    }

    #[test]
    fn the_text_has_every_number_and_nothing_to_mask() {
        let lines = text_lines(&facts());
        assert_eq!(
            lines,
            [
                "Driver in use: 1.0.3.0, protocol 1.2, capabilities 0x1f",
                "Driver read pick-up delay: event avg 0.15 ms, max 1.70 ms (1200 reads); \
                 ACL avg 0.09 ms, max 0.20 ms (7 reads)",
                "Driver counters since the open: control 40 (0 KB, 0 failed, 0 timed out, 0 cancelled); \
                 data in 1207 (8 KB, 0 failed, 0 timed out, 2 cancelled); \
                 data out 5000 (120563270 KB, 1 failed, 0 timed out, 0 cancelled); \
                 isochronous in 0 (0 KB, 0 failed, 0 timed out, 0 cancelled); \
                 isochronous out 0 (0 KB, 0 failed, 0 timed out, 0 cancelled); \
                 isochronous packets failed in 3 out 0, reads without a good packet 0, gaps 4; \
                 longest completion 12.3 us",
            ]
        );
        // The numbers come through a masked copy as they are
        let text = lines.join("\n");
        assert_eq!(crate::diag::Masker::new().mask(&text), text);
    }

    #[test]
    fn an_older_driver_tells_what_it_has() {
        let v1_1 = ipc::DriverFacts { protocol_minor: 1, capabilities: 0xf, counts: None, ..facts() };
        assert_eq!(text_lines(&v1_1).len(), 2);
        let v1_0 = ipc::DriverFacts { protocol_minor: 0, capabilities: 7, event_reads: None, acl_reads: None, ..v1_1 };
        assert_eq!(text_lines(&v1_0), ["Driver in use: 1.0.3.0, protocol 1.0, capabilities 0x7"]);
    }

    #[cfg(windows)]
    #[test]
    fn the_transports_facts_become_the_protocols() {
        use hci_transport::usb_link::driver::{DriverFacts, DriverStats, ReadTiming};
        use std::time::Duration;
        let us = Duration::from_micros;
        let mut stats = DriverStats { isoch_gaps: 4, completion_max: 123, ..Default::default() };
        (stats.pipe_in.completed, stats.pipe_out.failed, stats.isoch_in.timed_out) = (5, 6, 7);
        let f = to_ipc(&DriverFacts {
            version: driver_proto::VersionInfo::current([1, 0, 3, 0]),
            events: Some(ReadTiming { reads: 2, avg: us(150), max: us(200), pipe_max: us(100) }),
            acl: None,
            stats: Some(stats),
        });
        let protocol = (driver_proto::PROTOCOL_MAJOR, driver_proto::PROTOCOL_MINOR);
        assert_eq!((f.version.as_str(), (f.protocol_major, f.protocol_minor)), ("1.0.3.0", protocol));
        assert_eq!(f.capabilities, driver_proto::ALL_CAPABILITIES);
        let events = f.event_reads.unwrap();
        assert!((events.avg_us - 150.0).abs() < 1e-6 && (events.max_us - 200.0).abs() < 1e-6);
        assert_eq!((events.reads, f.acl_reads), (2, None));
        let c = f.counts.unwrap();
        assert_eq!((c.data_in.completed, c.data_out.failed, c.isoch_in.timed_out, c.isoch_gaps), (5, 6, 7, 4));
        assert!((c.completion_max_us - 12.3).abs() < 1e-9);
    }
}
