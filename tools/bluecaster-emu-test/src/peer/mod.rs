//! The debug peer (docs/debug-peer.md): a keyboard, mouse and file transfer
//! device, or a stand-in for Windows, that does what it is told over TCP.
//! Here: a client of its command channel, its scenario files, and the cases
//! built on both. The peer itself is `tools/bluecaster-emu-peer`; the one it
//! replaces, `tools/emu/debug_peer.py`, runs with `--python-peer`.

pub mod cases;
pub mod client;
pub mod reports;
pub mod scenario;
