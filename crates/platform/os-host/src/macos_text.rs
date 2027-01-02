//! Reads what macOS' own tools print. Plain text in, values out: nothing
//! here asks the system, so the tests run everywhere.

use std::time::Duration;

/// The strings of an array as `defaults read` prints it: one per line in
/// parentheses, in quotes when they hold more than letters and digits
/// (`"ja-JP",` or `en,`)
pub(crate) fn defaults_array(text: &str) -> Vec<String> {
    let Some((_, rest)) = text.split_once('(') else { return Vec::new() };
    let Some((inside, _)) = rest.rsplit_once(')') else { return Vec::new() };
    inside.split(',').map(|s| s.trim().trim_matches('"')).filter(|s| !s.is_empty()).map(str::to_owned).collect()
}

/// A time as `sysctl` prints it (`{ sec = 1700000000, usec = 250000 } Tue
/// Nov 14 ...`), since 1970. None for zero too: that is how macOS says that
/// a thing has not happened since it started.
pub(crate) fn sysctl_time(text: &str) -> Option<Duration> {
    let field = |name: &str| -> Option<u64> {
        let rest = text.split_once(name)?.1.trim_start().strip_prefix('=')?.trim_start();
        rest[..rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len())].parse().ok()
    };
    // " usec" holds "sec" too, but comes second
    let t = Duration::from_secs(field("sec")?) + Duration::from_micros(field("usec")?);
    (!t.is_zero()).then_some(t)
}

/// `pmset -g`: Low Power Mode is on
pub(crate) fn low_power_mode(text: &str) -> bool {
    text.lines().any(|l| l.split_whitespace().eq(["lowpowermode", "1"]))
}

/// The names `ps -o comm=` lists, one per line
pub(crate) fn program_names(text: &str) -> Vec<String> {
    text.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_owned).collect()
}

/// macOS' version ("14.6.1") and build ("23G93") as one text
pub(crate) fn version(product: &str, build: Option<&str>) -> String {
    match build {
        Some(build) => format!("macOS {product}, build {build}"),
        None => format!("macOS {product}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_version_names_its_build() {
        assert_eq!(version("14.6.1", Some("23G93")), "macOS 14.6.1, build 23G93");
        assert_eq!(version("15.1", None), "macOS 15.1");
    }

    #[test]
    fn the_languages_in_their_order() {
        assert_eq!(
            defaults_array("(\n    \"ja-JP\",\n    \"zh-Hant-TW\",\n    en\n)\n"),
            ["ja-JP", "zh-Hant-TW", "en"]
        );
        assert!(defaults_array("(\n)\n").is_empty());
        assert!(defaults_array("").is_empty());
    }

    #[test]
    fn a_kernel_time() {
        assert_eq!(
            sysctl_time("{ sec = 1700000000, usec = 250000 } Tue Nov 14 22:13:20 2023\n"),
            Some(Duration::from_micros(1_700_000_000_250_000))
        );
        // A Mac that has not slept since it started
        assert_eq!(sysctl_time("{ sec = 0, usec = 0 } Thu Jan  1 00:00:00 1970\n"), None);
        assert_eq!(sysctl_time(""), None);
    }

    #[test]
    fn low_power_mode_from_the_settings_in_use() {
        assert!(low_power_mode("Currently in use:\n standby              1\n lowpowermode         1\n"));
        assert!(!low_power_mode("Currently in use:\n standby              1\n lowpowermode         0\n"));
        // A Mac without it
        assert!(!low_power_mode("Currently in use:\n standby              1\n"));
    }

    #[test]
    fn programs_keep_the_spaces_in_their_names() {
        assert_eq!(program_names("launchd\nActivity Monitor\n\n"), ["launchd", "Activity Monitor"]);
    }
}
