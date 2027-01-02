//! End-to-end tests of KikuLink without Bluetooth hardware: starts
//! `kikulink-core` and the emulated devices it talks to, and checks logs,
//! HCI captures and the decoded sound. docs/emu-test-dev.md describes it.
//!
//! - [`case`]: what a case is, as data
//! - [`stage`]: runs one case, [`checks`] judges it
//! - [`runner`]: runs many, in parallel, and prints the summary
//! - [`suites`]: the cases
//! - [`process`]: programs that never outlive their case
//! - [`report`], [`wav`], [`tone`], [`pklg`], [`pairing`]: reading what a case
//!   leaves
//! - [`headphones`]: describes the emulated headphones of a case
//! - [`ipc`]: a client of the core's IPC, and [`clients`]: what one does in a
//!   case
//! - [`multi`]: several headphones at once, [`mod@sink`]: KikuLink's A2DP sink
//!   tool; [`replay`] and [`sound`] are theirs
//! - [`receiver`]: the receiver that measures KikuLink's stream
//! - [`le_probe`]: headphones that record what KikuLink sets up and sends
//! - [`voice`]: the headset microphone
//! - [`peer`]: a client of the debug peer, and its scenarios
//! - [`hid`]: KikuLink's keyboards and mice against that peer
//! - [`le_pairing`], [`le_audio`], [`auracast`], [`hearing_aid`]: the cases of
//!   those suites
//! - [`pipewire`]: a sound system for the cases that capture the system's
//!   sound on Linux, also for other tests (`kikulink-emu-pipewire`)
//! - [`system`]: the cases that use this Linux system's own Bluetooth
//! - [`window`]: the cases of KikuLink's window
//! - [`watch`]: what the virtual adapters tell during a case

pub mod args;
pub mod auracast;
pub mod case;
pub mod checks;
pub mod clients;
mod g722;
pub mod headphones;
pub mod hearing_aid;
pub mod hid;
pub mod ipc;
pub mod le_audio;
pub mod le_pairing;
pub mod le_probe;
pub mod multi;
mod os;
pub mod pairing;
pub mod peer;
pub mod pipewire;
pub mod pklg;
pub mod process;
pub mod receiver;
pub mod replay;
pub mod report;
pub mod runner;
pub mod sink;
pub mod sound;
pub mod stage;
pub mod suites;
pub mod system;
pub mod tone;
pub mod voice;
pub mod watch;
pub mod wav;
pub mod window;

/// The address of the emulated headphones (`kikulink-emu-headset`)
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
