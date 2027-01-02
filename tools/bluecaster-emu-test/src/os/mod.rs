//! What differs between systems, mostly calls std has no way for: ending
//! everything a case started, also what its programs started themselves,
//! reading what Windows encrypted, and connecting to the core.
//! The only unsafe code of the crate.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(not(windows))]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
pub use linux::{ActingAs, TURN_OFF, TURN_ON, is_root, switch, take_channel, terminal};
#[cfg(target_os = "linux")]
pub use unix::interrupt;
#[cfg(not(windows))]
pub use unix::{Connection, Group, as_user, kill, log_pipe, read_secret, socket, terminate};
#[cfg(windows)]
pub use windows::{Connection, Group, as_user, kill, log_pipe, read_secret, socket, terminate};
