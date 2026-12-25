//! Finding devices: the role [`Discovery`] and what a scan finds. The LE
//! scan for LE Audio devices is [`crate::GattClient::le_scan`].

/// A device found by [`Discovery::scan`]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredDevice {
    pub addr: [u8; 6],
    pub name: String,
    pub class_of_device: u32,
    pub rssi: i8,
}

impl DiscoveredDevice {
    /// Major device class "Audio/Video"
    pub fn is_audio(&self) -> bool {
        (self.class_of_device >> 8) & 0x1F == 0x04
    }
}

/// An LE advertiser heard
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NearbyLe {
    pub addr: [u8; 6],
    /// A random address (else public)
    pub random: bool,
    pub name: String,
    /// dBm, of its last report
    pub rssi: i8,
    pub appearance: u16,
    pub connectable: bool,
}

/// Finding classic devices (and, for a look around, every LE advertiser),
/// and asking one for its name
pub trait Discovery: Send + Sync {
    /// GAP inquiry for about `seconds` ([`Discovery::scan_with`])
    fn scan(&self, seconds: u32) -> Vec<DiscoveredDevice>;

    /// GAP inquiry for about `seconds` (3..60), with name requests for the
    /// devices that did not send their name. `on_found` gets the list each
    /// time a device answers or a name comes, so it can be shown at once;
    /// [`Discovery::stop_scan`] ends the scan early.
    fn scan_with(&self, seconds: u32, on_found: &mut dyn FnMut(&[DiscoveredDevice])) -> Vec<DiscoveredDevice>;

    /// Ends a running scan early: it returns what it found so far
    fn stop_scan(&self);

    /// The running (or last) scan was stopped
    fn scan_stopped(&self) -> bool;

    /// A plain LE scan of about `seconds` (2..30), for Adapter > Share with
    /// Windows: every advertiser heard, strongest first. None while no
    /// stack runs or an LE Audio scan runs.
    fn le_survey(&self, seconds: u32) -> Option<Vec<NearbyLe>>;

    /// The name `addr` gives now, asked over the link the stack has to it:
    /// a profile may carry another (issue #237: an old one without it).
    /// None when it does not answer.
    fn remote_name(&self, addr: [u8; 6]) -> Option<String>;
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    /// A host with no stack behind it: one speaker around, whose name comes
    /// late
    #[derive(Default)]
    struct Fake(AtomicBool);

    impl Discovery for Fake {
        fn scan(&self, seconds: u32) -> Vec<DiscoveredDevice> {
            self.scan_with(seconds, &mut |_| {})
        }

        fn scan_with(&self, _: u32, on_found: &mut dyn FnMut(&[DiscoveredDevice])) -> Vec<DiscoveredDevice> {
            self.0.store(false, Ordering::Release);
            let mut found =
                vec![DiscoveredDevice { addr: [1; 6], name: String::new(), class_of_device: 0x240414, rssi: -50 }];
            on_found(&found);
            if !self.scan_stopped() {
                found[0].name = "Speaker".into();
                on_found(&found);
            }
            found
        }

        fn stop_scan(&self) {
            self.0.store(true, Ordering::Release);
        }

        fn scan_stopped(&self) -> bool {
            self.0.load(Ordering::Acquire)
        }

        fn le_survey(&self, _: u32) -> Option<Vec<NearbyLe>> {
            None
        }

        fn remote_name(&self, addr: [u8; 6]) -> Option<String> {
            (addr == [1; 6]).then(|| "Speaker".into())
        }
    }

    #[test]
    fn a_scan_runs_over_a_host_without_a_stack() {
        let host: &dyn Discovery = &Fake::default();
        let mut shown = Vec::new();
        let found = host.scan_with(10, &mut |d| shown.push(d[0].name.clone()));
        assert_eq!(shown, ["", "Speaker"]);
        assert!(found[0].is_audio());
        // Stopped from the callback: what was found so far
        assert_eq!(host.scan_with(10, &mut |_| host.stop_scan())[0].name, "");
        assert!(host.scan_stopped());
    }
}
