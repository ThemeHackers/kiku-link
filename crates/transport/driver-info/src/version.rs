//! Which of two builds of BlueCaster's own driver is newer: the installed
//! one (the device's driver date and version) against the package the app
//! ships (`DriverVer` of its INF).
//!
//! Compared as Windows ranks two packages for one device: the date first,
//! then the version. The version alone does not do: a package stamped
//! without a version of its own carries the time of day it was built.

use std::fmt;

use crate::DriverInfo;
use crate::inf::Inf;

/// The hardware ID of the own driver's INF. No device reports it; it marks
/// the INF as BlueCaster's.
const OWN_DRIVER_HARDWARE_ID: &str = r"USB\BLUECASTER_USB_PASSTHROUGH";
/// Days between 1601-01-01 (FILETIME's start) and 1970-01-01
const FILETIME_EPOCH_DAYS: i64 = 134_774;
/// A day in FILETIME's 100 ns units
const FILETIME_DAY: u64 = 24 * 60 * 60 * 10_000_000;

/// The date of a driver, ordered by time
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DriverDate {
    pub year: u16,
    pub month: u8,
    pub day: u8,
}

impl DriverDate {
    /// `mm/dd/yyyy`, as `DriverVer` has it (`-` separates too)
    pub fn parse(text: &str) -> Option<DriverDate> {
        let parts: Vec<&str> = text.trim().split(['/', '-']).collect();
        let [month, day, year] = parts[..] else { return None };
        let number = |s: &str, max_len: usize| -> Option<u16> {
            (!s.is_empty() && s.len() <= max_len && s.bytes().all(|b| b.is_ascii_digit()))
                .then(|| s.parse().ok())
                .flatten()
        };
        let (month, day, year) = (number(month, 2)?, number(day, 2)?, number(year, 4)?);
        ((1..=12).contains(&month) && (1..=31).contains(&day) && year >= 1601).then_some(DriverDate {
            year,
            month: month as u8,
            day: day as u8,
        })
    }

    /// From a FILETIME (Windows keeps a driver's date as midnight UTC)
    pub fn from_filetime(filetime: u64) -> Option<DriverDate> {
        // Days to a civil date, with years that start in March, so that a
        // leap day is a year's last day
        let days = (filetime / FILETIME_DAY) as i64 - FILETIME_EPOCH_DAYS + 719_468;
        let era = days.div_euclid(146_097);
        let day_of_era = days.rem_euclid(146_097);
        let year_of_era = (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let shifted = (5 * day_of_year + 2) / 153;
        let month = if shifted < 10 { shifted + 3 } else { shifted - 9 };
        let year = year_of_era + era * 400 + i64::from(month <= 2);
        Some(DriverDate {
            year: u16::try_from(year).ok()?,
            month: month as u8,
            day: (day_of_year - (153 * shifted + 2) / 5 + 1) as u8,
        })
    }
}

/// The date and version of a driver package. Ordered as Windows ranks
/// packages: by date, then by version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DriverVer {
    pub date: DriverDate,
    pub version: [u16; 4],
}

impl DriverVer {
    /// `mm/dd/yyyy,w[.x[.y[.z]]]`: the value of an INF's `DriverVer`. None
    /// without a version, which Windows allows but BlueCaster's package
    /// always has.
    pub fn parse(text: &str) -> Option<DriverVer> {
        let (date, version) = text.split_once(',')?;
        Some(DriverVer { date: DriverDate::parse(date)?, version: parse_version(version)? })
    }

    /// Of a package, from its INF
    pub fn of_inf(inf: &Inf) -> Option<DriverVer> {
        DriverVer::parse(&inf.version_value("DriverVer")?)
    }

    /// Of the driver installed on a device; None when Windows does not
    /// tell both the date and the version
    pub fn of_device(driver: &DriverInfo) -> Option<DriverVer> {
        Some(DriverVer { date: driver.date?, version: parse_version(&driver.version)? })
    }
}

impl fmt::Display for DriverVer {
    /// "0.1.0.0 (2026-12-22)"
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c, d] = self.version;
        let DriverDate { year, month, day } = self.date;
        write!(f, "{a}.{b}.{c}.{d} ({year:04}-{month:02}-{day:02})")
    }
}

/// `w[.x[.y[.z]]]`, each up to 65535; what is left out is 0
fn parse_version(text: &str) -> Option<[u16; 4]> {
    let mut version = [0u16; 4];
    let parts: Vec<&str> = text.trim().split('.').collect();
    if parts.len() > version.len() {
        return None;
    }
    for (v, part) in version.iter_mut().zip(parts) {
        if !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *v = part.parse().ok()?;
    }
    Some(version)
}

/// The shipped package is an update of the installed driver. False when
/// either version is unknown, and when the installed one is newer: the
/// protocol handshake decides whether that one still works.
pub fn is_update(shipped: Option<DriverVer>, installed: Option<DriverVer>) -> bool {
    matches!((shipped, installed), (Some(s), Some(i)) if s > i)
}

/// The INF is a package of BlueCaster's own driver, whatever name Windows
/// published it under
pub fn is_own_package(inf: &Inf) -> bool {
    inf.hardware_ids().iter().any(|id| id == OWN_DRIVER_HARDWARE_ID)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ver(text: &str) -> DriverVer {
        DriverVer::parse(text).unwrap_or_else(|| panic!("{text}"))
    }

    #[test]
    fn driver_ver_formats() {
        let v = ver("12/22/2026,0.1.0.0");
        assert_eq!((v.date, v.version), (DriverDate { year: 2026, month: 12, day: 22 }, [0, 1, 0, 0]));
        assert_eq!(v.to_string(), "0.1.0.0 (2026-12-22)");
        // Spaces, dashes, one-digit months and short versions are valid
        assert_eq!(ver(" 1-2-2027 , 1.2 "), ver("01/02/2027,1.2.0.0"));
        // stampinf's time of day
        assert_eq!(ver("12/22/2026,18.4.59.123").version, [18, 4, 59, 123]);
        assert_eq!(ver("12/22/2026,65535.0.0.65535").version, [65535, 0, 0, 65535]);
    }

    #[test]
    fn malformed_driver_ver_is_none() {
        for text in [
            "",
            "12/22/2026",
            "12/22/2026,",
            "0.1.0.0",
            ",0.1.0.0",
            "13/22/2026,1.0.0.0",
            "12/32/2026,1.0.0.0",
            "0/1/2026,1.0.0.0",
            "2026/12/22,1.0.0.0",
            "12/22/26,1.0.0.0",
            "12/22,1.0.0.0",
            "12/22/2026,1.0.0.0.0",
            "12/22/2026,1..0.0",
            "12/22/2026,65536.0.0.0",
            "12/22/2026,+1.0.0.0",
            "12/22/2026,a.b.c.d",
            "$DATE$,*",
        ] {
            assert_eq!(DriverVer::parse(text), None, "{text:?}");
        }
    }

    #[test]
    fn dates_from_filetime() {
        let date = |days: i64| DriverDate::from_filetime((days + FILETIME_EPOCH_DAYS) as u64 * FILETIME_DAY);
        let is = |year, month, day| Some(DriverDate { year, month, day });
        assert_eq!(DriverDate::from_filetime(0), is(1601, 1, 1));
        assert_eq!(date(0), is(1970, 1, 1));
        assert_eq!(date(11_016), is(2000, 2, 29));
        assert_eq!(date(11_017), is(2000, 3, 1));
        // 2006-06-21, the date of every inbox driver of Windows
        assert_eq!(DriverDate::from_filetime(127_953_216_000_000_000), is(2006, 6, 21));
        // The time of day does not matter
        assert_eq!(DriverDate::from_filetime(127_953_216_000_000_000 + FILETIME_DAY - 1), is(2006, 6, 21));
    }

    #[test]
    fn the_date_counts_before_the_version() {
        // Built in the morning after a build of the evening before
        assert!(ver("12/23/2026,9.0.0.0") > ver("12/22/2026,18.0.0.0"));
        assert!(ver("01/01/2027,0.1.0.0") > ver("12/31/2026,0.1.0.0"));
        assert!(ver("12/22/2026,0.1.10.0") > ver("12/22/2026,0.1.9.0"));
    }

    #[test]
    fn only_a_newer_package_is_an_update() {
        let (old, new) = (ver("12/22/2026,0.1.0.0"), ver("01/15/2027,0.2.0.0"));
        assert!(is_update(Some(new), Some(old)));
        assert!(!is_update(Some(old), Some(new)));
        assert!(!is_update(Some(old), Some(old)));
        assert!(!is_update(None, Some(old)));
        assert!(!is_update(Some(new), None));
    }

    #[test]
    fn versions_of_a_package_and_of_a_device() {
        let inf = Inf::parse("[Version]\nDriverVer = 12/22/2026,0.1.0.0 ; stamped\n");
        assert_eq!(DriverVer::of_inf(&inf), Some(ver("12/22/2026,0.1.0.0")));
        // Not stamped (the .inx)
        assert_eq!(DriverVer::of_inf(&Inf::parse("[Version]\nDriverVer =\n")), None);
        assert_eq!(DriverVer::of_inf(&Inf::parse("[Version]\n")), None);
        let device = DriverInfo {
            version: "0.1.0.0".into(),
            date: Some(DriverDate { year: 2026, month: 12, day: 22 }),
            ..Default::default()
        };
        assert_eq!(DriverVer::of_device(&device), DriverVer::of_inf(&inf));
        assert_eq!(DriverVer::of_device(&DriverInfo { date: None, ..device.clone() }), None);
        assert_eq!(DriverVer::of_device(&DriverInfo { version: String::new(), ..device }), None);
    }

    /// The INF the driver is built from: the mark must be in it
    #[test]
    fn the_own_package_is_recognised() {
        let inx = include_str!("../../../../drivers/bluecaster-usb/bluecasterusb.inx");
        // As stampinf leaves it for this architecture
        assert!(is_own_package(&Inf::parse(&inx.replace("$ARCH$", crate::inf::this_arch()))));
        let other = "[Manufacturer]\n%M% = Models\n[Models]\nx = Inst, USB\\VID_0BDA&PID_8771\n";
        assert!(!is_own_package(&Inf::parse(other)));
    }
}
