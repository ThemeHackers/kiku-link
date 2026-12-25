//! `bluecaster-hci-open`: opens a Bluetooth controller of the system for
//! BlueCaster, and hands the open socket over. It is the only program of
//! BlueCaster on Linux with a privilege (the file capability CAP_NET_ADMIN,
//! packaging/linux), so that the core needs none. To share the adapter with
//! the system (docs/shared-radio-dev.md) it also opens the kernel's node of
//! virtual controllers. That takes a second capability, CAP_DAC_OVERRIDE,
//! which it gets only from `install-helper.sh --share`.
//!
//! The core starts it with one end of a Unix socket pair as its standard
//! input (hci-open-proto has the arguments and the answer). It turns the
//! controller off, binds the controller's user channel, gives its privilege
//! up, answers and ends.
//!
//! # Threat notes
//!
//! Any local user can run it, with arguments and a standard input of their
//! choice. What they get from it is what it is for: they can take any
//! Bluetooth controller away from the system, end the connections over it,
//! and talk HCI to it until they close the socket. That includes everything
//! HCI can do: scanning, connecting, and vendor commands to the chip.
//!
//! With the second capability they also get virtual controllers. A virtual
//! controller can present any device to the system, a keyboard for example.
//! On a computer with several users, this may let one of them type into
//! another's session. That is why this capability is not given by default.
//!
//! They get nothing more. The privilege is used for two calls, whose only
//! input is a number from 0 to 999, and to open one file, whose path is fixed
//! here. No other file is opened, no variable of the environment is looked
//! at, no program is started, and nothing is logged. The privilege is gone
//! before the answer is sent.
//!
//! Every line here runs with that privilege: keep it this small.

#![forbid(unsafe_code)]

#[cfg(target_os = "linux")]
mod linux;

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    linux::main()
}

#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    eprintln!("bluecaster-hci-open is not available on this system.");
    std::process::ExitCode::FAILURE
}
