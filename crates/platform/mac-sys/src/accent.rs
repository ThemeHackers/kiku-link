//! The accent colour the user chose in System Settings.
//!
//! Not run on a Mac yet.

use objc2::rc::autoreleasepool;
use objc2_app_kit::{NSColor, NSColorSpace};

/// The accent colour in sRGB: red, green and blue, 0.0..=1.0. None if AppKit
/// cannot convert it
pub fn accent_color() -> Option<[f64; 3]> {
    autoreleasepool(|_| {
        let color = NSColor::controlAccentColor().colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())?;
        Some([color.redComponent(), color.greenComponent(), color.blueComponent()])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_accent_colour_is_a_colour() {
        let color = accent_color().unwrap();
        assert!(color.iter().all(|c| (0.0..=1.0).contains(c)), "{color:?}");
    }
}
