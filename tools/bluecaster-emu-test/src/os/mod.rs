//! The few calls std has no way for: ending everything a case started, also
//! what its programs started themselves, and reading what Windows encrypted.
//! The only unsafe code of the crate.

#[cfg(not(windows))]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(not(windows))]
pub use unix::{Group, kill, read_secret, terminate};
#[cfg(windows)]
pub use windows::{Group, kill, read_secret, terminate};
