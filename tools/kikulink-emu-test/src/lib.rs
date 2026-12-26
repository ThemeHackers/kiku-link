//! End-to-end tests of KikuLink without Bluetooth hardware: starts
//! `kikulink-core` and the emulated devices it talks to, and checks logs,
//! HCI captures and the decoded sound. Replaces `tools/emu/run_test.py` suite
//! by suite: docs/virtual-controller-dev.md.
//!
//! - [`case`]: what a case is, as data
//! - [`stage`]: runs one case, [`checks`] judges it
//! - [`runner`]: runs many, in parallel, and prints the summary
//! - [`suites`]: the cases
//! - [`process`]: programs that never outlive their case
//! - [`report`], [`wav`], [`tone`], [`pklg`], [`pairing`]: reading what a case
//!   leaves
//! - [`headphones`]: describes the emulated headphones of a case
//! - [`peer`]: a client of the debug peer, and its scenarios
//! - [`hid`]: KikuLink's keyboards and mice against that peer
//! - [`hid`]: KikuLink's keyboards and mice against that peer
//! - [`le_pairing`], [`hearing_aid`]: the cases of those suites

pub mod args;
pub mod case;
pub mod checks;
mod g722;
pub mod headphones;
pub mod hearing_aid;
pub mod hid;
pub mod le_audio;
pub mod le_pairing;
mod os;
pub mod pairing;
pub mod peer;
pub mod pklg;
pub mod process;
pub mod report;
pub mod runner;
pub mod stage;
pub mod suites;
pub mod tone;
pub mod wav;

/// The address of the emulated headphones (`kikulink-emu-headset`, `emu_sink.py`)
pub const SINK_ADDRESS: &str = "00:A2:D0:00:00:02";
/// The address of KikuLink's own adapter
pub const KIKULINK_ADDRESS: &str = "00:A2:D0:00:00:01";

/// A log or report as text, with `\n` line ends; empty if there is none
pub fn read_text(path: &std::path::Path) -> String {
    std::fs::read(path).map(|bytes| text_of(&bytes)).unwrap_or_default()
}

/// What a program wrote, as text with `\n` line ends
pub fn text_of(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace("\r\n", "\n")
}

/// The program file `name` on this system
pub fn exe(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

/// The tests' own patterns: a mistake in one is a mistake in the source
pub(crate) fn regex(pattern: &str) -> regex::Regex {
    regex::Regex::new(pattern).unwrap_or_else(|e| panic!("{e}"))
}
