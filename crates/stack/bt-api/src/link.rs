//! Classic links with devices: the role [`Links`]. What is read of a link
//! (RSSI, AFH map, features, clock) goes into the link statistics
//! ([`media_queue::stats::LinkStats`], [`crate::Adapter::stats`]).

use std::time::Duration;

/// The classic links (ACL) with devices: which came up and how old they are,
/// taking over one a device opened, dropping one, and the AFH policy
pub trait Links: Send + Sync {
    /// How long the link to `addr` has been up, if it is
    fn link_age(&self, addr: [u8; 6]) -> Option<Duration>;

    /// The device opened a link to the PC since the last call (resets), as
    /// headphones turned back on do
    fn device_came_back(&self, addr: [u8; 6]) -> bool;

    /// The device that last opened a link to the PC since the last call
    /// (resets), whichever it is
    fn link_came_up(&self) -> Option<[u8; 6]>;

    /// The device opened a link to the PC itself (turned on, it connected to
    /// the PC), it is still up, and no stream ran on it yet. Not the link of
    /// a stream that just ended. Claims it: true once.
    fn take_link_from_device(&self, addr: [u8; 6]) -> bool;

    /// The headphones ended the last lost connection themselves: turned off
    /// (Remote Device Terminated due to Power Off) or switched away by their
    /// user (Remote User Terminated). Not a link that faded (out of range).
    fn lost_to_the_device(&self) -> bool;

    /// Ends the link to the last device the stream went to, and waits for it.
    /// A link that came up and then went silent otherwise stays until its
    /// supervision timeout, and one of a stream that ended would keep the
    /// headphones from going to another device (issue #270). Profile and
    /// channel closes on their way are given a moment to be confirmed first
    /// (issue #602).
    fn drop_acl_link(&self, timeout: Duration);

    /// Closes the classic link to `addr` that no stream uses: for its LE
    /// side (some headphones leave LE connects unanswered while a classic
    /// link is up), or to leave a device that connected itself to a phone.
    /// True if a link was up.
    fn release_classic_link(&self, addr: [u8; 6]) -> bool;

    /// AFH policy: "auto", "off", Wi-Fi channels such as "6,11" or
    /// "blend-mild" / "-medium" / "-strong" (experimental); takes effect
    /// within seconds, also on a running link
    fn set_afh_policy(&self, policy: &str);

    /// Whether a stored Classic link key exists for `addr`.
    fn has_link_key(&self, _addr: [u8; 6]) -> bool {
        true
    }

    /// True if a Classic ACL link came up from a device other than `addr`.
    fn has_other_link_came_up(&self, _addr: [u8; 6]) -> bool {
        false
    }

    /// Forces an immediate AFH host channel classification refresh.
    fn refresh_afh(&self) {}
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// A host with no stack behind it: a device that opened a link itself
    #[derive(Default)]
    struct Fake {
        up: Mutex<Option<[u8; 6]>>,
        /// Not told yet by link_came_up
        new: Mutex<Option<[u8; 6]>>,
        claimed: Mutex<bool>,
    }

    impl Links for Fake {
        fn link_age(&self, addr: [u8; 6]) -> Option<Duration> {
            (*self.up.lock().unwrap() == Some(addr)).then_some(Duration::from_secs(1))
        }

        fn device_came_back(&self, addr: [u8; 6]) -> bool {
            self.new.lock().unwrap().take_if(|a| *a == addr).is_some()
        }

        fn link_came_up(&self) -> Option<[u8; 6]> {
            self.new.lock().unwrap().take()
        }

        fn take_link_from_device(&self, addr: [u8; 6]) -> bool {
            self.link_age(addr).is_some() && !std::mem::replace(&mut *self.claimed.lock().unwrap(), true)
        }

        fn lost_to_the_device(&self) -> bool {
            false
        }

        fn drop_acl_link(&self, _: Duration) {
            *self.up.lock().unwrap() = None;
        }

        fn release_classic_link(&self, addr: [u8; 6]) -> bool {
            self.up.lock().unwrap().take_if(|a| *a == addr).is_some()
        }

        fn set_afh_policy(&self, _: &str) {}
    }

    #[test]
    fn a_link_of_the_device_is_taken_once_without_a_stack() {
        const DEVICE: [u8; 6] = [3; 6];
        let fake = Fake { up: Mutex::new(Some(DEVICE)), new: Mutex::new(Some(DEVICE)), ..Default::default() };
        let host: &dyn Links = &fake;
        assert!(!host.device_came_back([4; 6]) && host.device_came_back(DEVICE));
        assert_eq!(host.link_came_up(), None);
        assert!(host.take_link_from_device(DEVICE) && !host.take_link_from_device(DEVICE));
        assert!(host.release_classic_link(DEVICE) && !host.release_classic_link(DEVICE));
        assert_eq!(host.link_age(DEVICE), None);
    }
}
