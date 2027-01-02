//! An audio output of this PC: stereo, 48 kHz.
//!
//! - `cpal.rs`: Windows and macOS
//! - `alsa.rs`: Linux, without a need for ALSA's files when this is built

#[cfg(target_os = "linux")]
#[path = "alsa.rs"]
mod system;
#[cfg(not(target_os = "linux"))]
#[path = "cpal.rs"]
mod system;

pub use system::{Output, list};

/// The place of the output that is meant: by its number, or by a part of its
/// name
fn choose(names: &[String], wanted: &str) -> Result<usize, String> {
    let unknown = || format!("--play: no audio output matches \"{wanted}\". Use --list-audio to list the outputs.");
    if let Ok(number) = wanted.parse::<usize>() {
        return if number < names.len() { Ok(number) } else { Err(unknown()) };
    }
    let part = wanted.to_lowercase();
    // The whole name first: others may contain it
    let whole = names.iter().position(|name| name.to_lowercase() == part);
    whole.or_else(|| names.iter().position(|name| name.to_lowercase().contains(&part))).ok_or_else(unknown)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_output_is_chosen_by_number_or_name() {
        let names = ["Speakers (USB)", "Headphones", "USB"].map(String::from);
        assert_eq!(choose(&names, "1"), Ok(1));
        assert_eq!(choose(&names, "head"), Ok(1));
        assert_eq!(choose(&names, "usb"), Ok(2));
        assert_eq!(choose(&names, "speak"), Ok(0));
        assert!(choose(&names, "3").is_err() && choose(&names, "x").is_err());
    }
}
