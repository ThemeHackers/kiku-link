//! What powers the computer, as sysfs lists it. Not yet run on a laptop: the
//! tests make the files up as the kernel documents them
//! (Documentation/ABI/testing/sysfs-class-power).

use std::path::Path;

use os_api::power::PowerSource;

use crate::linux_usb::{folders, text};

/// One folder per battery and per power supply
pub(crate) const SUPPLIES: &str = "/sys/class/power_supply";

/// `root`: [`SUPPLIES`]. Without that folder the kernel does not tell, and
/// nothing is known; an empty one is a desktop computer's.
///
/// `saver` stays false: no file says for every computer whether the user has
/// chosen to save power.
pub(crate) fn source(root: &Path) -> PowerSource {
    if !root.is_dir() {
        return PowerSource::default();
    }
    let (mut battery, mut discharging) = (false, false);
    // Whether any supply delivers power, once there is one
    let mut supplied = None;
    for supply in folders(root).iter().map(|name| root.join(name)) {
        let is = |file: &str, value: &str| text(&supply, file).is_some_and(|t| t.eq_ignore_ascii_case(value));
        // The battery of a mouse, or of headphones
        if is("scope", "Device") {
            continue;
        }
        match text(&supply, "type").as_deref() {
            // An empty bay is listed, too
            Some("Battery") if !is("present", "0") => {
                battery = true;
                discharging |= is("status", "Discharging");
            }
            // A charger on a USB port is a "USB" supply. Not a "UPS": that
            // runs out as a battery does
            Some("Mains" | "USB" | "Wireless") => {
                // 2 is a supply whose voltage can be chosen
                supplied = Some(supplied == Some(true) || is("online", "1") || is("online", "2"));
            }
            _ => {}
        }
    }
    let ac = match supplied {
        Some(true) => Some(true),
        _ if discharging => Some(false),
        // A USB port without a charger, on a computer without a battery
        _ if !battery => Some(true),
        // No supply is listed: whether there is one is not known
        supplied => supplied,
    };
    PowerSource { ac, battery: Some(battery), saver: false }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::*;

    struct Sys(PathBuf);

    impl Drop for Sys {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    impl Sys {
        fn new(name: &str) -> Sys {
            let dir = std::env::temp_dir().join(format!("bluecaster-power-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Sys(dir)
        }

        fn supply(&self, name: &str, files: &[(&str, &str)]) {
            let dir = self.0.join(name);
            fs::create_dir_all(&dir).unwrap();
            for (file, value) in files {
                fs::write(dir.join(file), format!("{value}\n")).unwrap();
            }
        }

        fn source(&self) -> (Option<bool>, Option<bool>) {
            let s = source(&self.0);
            assert!(!s.saver);
            (s.ac, s.battery)
        }
    }

    #[test]
    fn a_laptop_on_mains_and_on_battery() {
        let sys = Sys::new("laptop");
        sys.supply("AC", &[("type", "Mains"), ("online", "1")]);
        sys.supply("BAT0", &[("type", "Battery"), ("present", "1"), ("status", "Charging")]);
        assert_eq!(sys.source(), (Some(true), Some(true)));
        // Too weak a charger: the battery helps out
        sys.supply("BAT0", &[("status", "Discharging")]);
        assert_eq!(sys.source(), (Some(true), Some(true)));
        sys.supply("AC", &[("online", "0")]);
        assert_eq!(sys.source(), (Some(false), Some(true)));
        // Kept from charging or discharging for a moment
        sys.supply("BAT0", &[("status", "Not charging")]);
        assert_eq!(sys.source(), (Some(false), Some(true)));
    }

    #[test]
    fn a_charger_on_any_usb_port_counts() {
        let sys = Sys::new("usb-c");
        sys.supply("BAT0", &[("type", "Battery"), ("status", "Discharging")]);
        assert_eq!(sys.source(), (Some(false), Some(true)));
        sys.supply("ucsi-source-psy-1", &[("type", "USB"), ("online", "0"), ("scope", "System")]);
        sys.supply("ucsi-source-psy-2", &[("type", "USB"), ("online", "1"), ("scope", "System")]);
        sys.supply("ucsi-source-psy-3", &[("type", "USB"), ("online", "0"), ("scope", "System")]);
        assert_eq!(sys.source(), (Some(true), Some(true)));
    }

    #[test]
    fn a_desktop_has_no_battery_whatever_its_mouse_has() {
        let sys = Sys::new("desktop");
        assert_eq!(sys.source(), (Some(true), Some(false)));
        sys.supply("hidpp_battery_0", &[("type", "Battery"), ("scope", "Device"), ("status", "Discharging")]);
        sys.supply("ucsi-source-psy-1", &[("type", "USB"), ("online", "0")]);
        sys.supply("BAT1", &[("type", "Battery"), ("present", "0")]);
        assert_eq!(sys.source(), (Some(true), Some(false)));
    }

    #[test]
    fn what_is_not_told_is_not_known() {
        let sys = Sys::new("unknown");
        assert_eq!(source(&sys.0.join("none")), PowerSource::default());
        sys.supply("BAT0", &[("type", "Battery"), ("status", "Unknown")]);
        assert_eq!(sys.source(), (None, Some(true)));
    }

    #[test]
    fn whatever_this_machine_has_is_read() {
        source(Path::new(SUPPLIES));
    }
}
