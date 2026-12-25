//! What macOS' power messages and power source names mean for the core.
//! Plain values: the tests run on every system.

use os_api::power::PowerEvent;

/// kIOMessageSystemWillSleep
const WILL_SLEEP: u32 = 0xE000_0280;
/// kIOMessageSystemHasPoweredOn
const HAS_POWERED_ON: u32 = 0xE000_0300;

/// The event a message of the system's power management (IOKit/IOMessage.h)
/// stands for. None for the others: the question whether the Mac may sleep
/// (kIOMessageCanSystemSleep), after which it may stay awake, and the first
/// message of a wake (kIOMessageSystemWillPowerOn), when devices such as the
/// USB adapter may not be back yet.
pub(crate) fn sleep_event(message: u32) -> Option<PowerEvent> {
    match message {
        WILL_SLEEP => Some(PowerEvent::Suspend),
        HAS_POWERED_ON => Some(PowerEvent::Resume),
        _ => None,
    }
}

/// Whether the source that powers the Mac (IOKit/ps/IOPowerSources.h) is
/// mains power. A UPS is not: it runs out as a battery does.
pub(crate) fn on_mains(source: &str) -> Option<bool> {
    match source {
        "AC Power" => Some(true),
        "Battery Power" | "UPS Power" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_event_per_sleep_and_per_wake() {
        let events = |messages: &[u32]| messages.iter().copied().filter_map(sleep_event).collect::<Vec<_>>();
        // Idle sleep asks first; closing the lid does not
        assert_eq!(events(&[0xE000_0270, 0xE000_0280]), [PowerEvent::Suspend]);
        assert_eq!(events(&[0xE000_0320, 0xE000_0300]), [PowerEvent::Resume]);
        // Asked, then kept awake by another program
        assert_eq!(events(&[0xE000_0270, 0xE000_0290]), []);
    }

    #[test]
    fn mains_power_is_told_from_batteries() {
        assert_eq!(on_mains("AC Power"), Some(true));
        assert_eq!(on_mains("Battery Power"), Some(false));
        assert_eq!(on_mains("UPS Power"), Some(false));
        assert_eq!(on_mains("Off Line"), None);
    }
}
