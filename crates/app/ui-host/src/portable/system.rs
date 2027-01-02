//! What windows/system.rs has, for the other systems. What only Windows has
//! is not there: a read finds nothing, and an action fails.

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use os_api::System as _;

use crate::service::Outcome;
use crate::shell::Accent;

/// The core's crash reports (bluecaster_core::crash_report, compiled here as
/// well: this process does not link the core's crate)
#[path = "../../../core/src/crash_report.rs"]
mod crash_report;

/// The program that opens a page or a folder as a double-click does
const OPENER: &str = if cfg!(target_os = "macos") { "/usr/bin/open" } else { "xdg-open" };

/// The older versions ran on Windows only
pub(crate) fn old_app_runs() -> bool {
    false
}

/// Asked before an update is installed, which happens on Windows only
pub(crate) fn core_runs() -> bool {
    false
}

/// Crash reports of panics go to `dir` from now on
pub(crate) fn install_crash_reports(dir: &Path, prefix: &str, about: &str) {
    let os = os_host::HostOs {}.os_version().unwrap_or_else(|| std::env::consts::OS.into());
    crash_report::install(dir, prefix, about, &os);
}

/// Writes a crash report -> its file
pub(crate) fn write_crash_report(reason: &str, details: &str) -> Option<PathBuf> {
    crash_report::write(reason, details)
}

/// No panic is caught here
pub(crate) fn catches_panic() -> bool {
    false
}

/// Opens a web page or a folder
pub(crate) fn open(target: &OsStr) -> io::Result<()> {
    run(Command::new(OPENER).arg(target))
}

/// Shows a file selected in the Finder; other systems open its folder
pub(crate) fn reveal(path: &Path) -> io::Result<()> {
    if cfg!(target_os = "macos") {
        return run(Command::new(OPENER).arg("-R").arg(path));
    }
    open(path.parent().unwrap_or(path).as_os_str())
}

fn run(command: &mut Command) -> io::Result<()> {
    let status = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status()?;
    if status.success() { Ok(()) } else { Err(io::Error::other(format!("{OPENER}: {status}"))) }
}

/// From macOS' accent colour. Not read on the other systems: the window keeps
/// its own accent colour there.
pub(crate) fn accent_colors() -> Option<Accent> {
    #[cfg(target_os = "macos")]
    return mac_sys::accent::accent_color().map(accent_of);
    #[cfg(not(target_os = "macos"))]
    None
}

/// The accent colour for each theme, from the one the system has. The window
/// writes white on it on the light theme and black on the dark one, so it
/// gets darker or lighter until that can be read. Windows has such shades of
/// its own.
#[cfg(any(target_os = "macos", test))]
fn accent_of(color: [f64; 3]) -> Accent {
    Accent { light: shade(color, 0.), dark: shade(color, 1.) }
}

/// `color` (sRGB, 0.0..=1.0) as "#rrggbb", moved towards black (`to` 0.0) or
/// white (1.0) in small steps, as far as text of the other of the two needs
#[cfg(any(target_os = "macos", test))]
fn shade(color: [f64; 3], to: f64) -> String {
    /// What WCAG 2 asks for text
    const CONTRAST: f64 = 4.5;
    const STEPS: u32 = 50;
    // A colour outside of sRGB has parts outside of the range
    let shades = (0..=STEPS).map(|step| {
        let amount = f64::from(step) / f64::from(STEPS);
        color.map(|c| ((c + (to - c) * amount).clamp(0., 1.) * 255.).round() as u8)
    });
    let readable = |rgb: &[u8; 3]| contrast(luminance(*rgb), 1. - to) >= CONTRAST;
    // The last step is black or white itself, which can always be read
    let [r, g, b] = shades.into_iter().find(readable).unwrap_or([(to * 255.) as u8; 3]);
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// WCAG 2's relative luminance of an sRGB colour
#[cfg(any(target_os = "macos", test))]
fn luminance(rgb: [u8; 3]) -> f64 {
    let [r, g, b] = rgb.map(|c| {
        let c = f64::from(c) / 255.;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// WCAG 2's contrast between two luminances
#[cfg(any(target_os = "macos", test))]
fn contrast(a: f64, b: f64) -> f64 {
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Only the set-up of the Windows service asks for this
pub(crate) fn run_elevated(_program: &Path, _args: &[&str]) -> Outcome {
    Outcome::NotStarted { detail: "The service is only available on Windows.".into() }
}

/// Updates are installers for Windows
pub(crate) fn start_installer(_path: &Path, _args: &str) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgb(hex: &str) -> [u8; 3] {
        let v = u32::from_str_radix(hex.strip_prefix('#').unwrap(), 16).unwrap();
        assert_eq!(hex.len(), 7);
        [(v >> 16) as u8, (v >> 8) as u8, v as u8]
    }

    #[test]
    fn a_colour_that_can_be_read_stays() {
        let blue = accent_of([0., 95. / 255., 184. / 255.]);
        assert_eq!(blue.light, "#005fb8");
        assert_ne!(blue.dark, blue.light);
        let yellow = accent_of([1., 0.8, 0.]);
        assert_eq!(yellow.dark, "#ffcc00");
        assert_ne!(yellow.light, yellow.dark);
    }

    #[test]
    fn text_can_be_read_on_every_accent() {
        let parts = [-0.2, 0., 0.25, 0.5, 0.75, 1., 1.2];
        for r in parts {
            for g in parts {
                for b in parts {
                    let a = accent_of([r, g, b]);
                    assert!(contrast(luminance(rgb(&a.light)), 1.) >= 4.5, "{a:?}");
                    assert!(contrast(luminance(rgb(&a.dark)), 0.) >= 4.5, "{a:?}");
                }
            }
        }
    }

    /// Yellow gets darker, not another colour
    #[test]
    fn the_hue_is_kept() {
        let [r, g, b] = rgb(&accent_of([1., 0.8, 0.]).light);
        assert!(r > g && g > b && b == 0);
        assert!((f64::from(g) / f64::from(r) - 0.8).abs() < 0.02);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn this_mac_has_an_accent() {
        let accent = accent_colors().unwrap();
        rgb(&accent.light);
        rgb(&accent.dark);
    }
}
